//! The agent inside each machine: a guest service of virtax, started by its init.
//!
//! It opens no network port. Init names a socket as its last argument; the controller calls it there through the
//! worker, and `headroom top` through the control API.

mod cgroup;
mod kernel;
mod watch;

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use headroom_proto::headroom::agent_server::{Agent, AgentServer};
use headroom_proto::headroom::{Orders, Seen};
use headroom_proto::virtax::init::guest_server::{Guest, GuestServer};
use headroom_proto::virtax::init::{ConfigureAnswer, ConfigureRequest, Hook, HookAnswer, HookRequest};
use rustix::mount::{MountFlags, mount};
use tokio::net::UnixListener;
use tokio::sync::Notify;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

use crate::cgroup::Workload;
use crate::kernel::{Memory, Processors, Unnamed, read};
use crate::watch::{Machine, Watch};

const CGROUPS: &str = "/run/headroom/cgroup";
const LOOK_EVERY: Duration = Duration::from_millis(25);
const GATHER_EVERY: u32 = 4;
const LONGEST_WAIT: Duration = Duration::from_secs(2);

const FIRMWARE: &str = "/sys/firmware/memmap";
const MEMORY: &str = "/sys/devices/system/memory";

struct Here {
    workload: Workload,
    base_mib: u64,
    /// `MemTotal`, and what virtax has given when it was that. Counting it reads a file for each 128 MiB, so it is
    /// done only when the kernel's own total changes.
    given: Cell<(u64, u64)>,
    unnamed: RefCell<Unnamed>,
    started: Instant,
}

impl Machine for Here {
    fn base_mib(&self) -> u64 {
        self.base_mib
    }
    fn memory(&self) -> io::Result<Memory> {
        let info = kernel::meminfo(&read("/proc/meminfo")?);
        if self.given.get().0 != info.total {
            self.given.set((info.total, kernel::given(Path::new(MEMORY), self.base_mib)?));
        }
        let total_mib = self.given.get().1;
        let now_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(Memory { total_mib, needs_mib: self.unnamed.borrow_mut().needs(now_ms, total_mib, &info) })
    }
    fn processors(&self) -> io::Result<Processors> {
        Ok(kernel::processors(&read("/proc/schedstat")?))
    }
    fn held(&self) -> io::Result<(u64, u64)> {
        self.workload.stat()
    }
    fn events(&self) -> io::Result<(u64, u64)> {
        self.workload.events()
    }
    fn brake(&self, at_mib: Option<u64>) -> io::Result<()> {
        self.workload.brake(at_mib)
    }
}

#[derive(Clone)]
struct Service {
    watch: Arc<Mutex<Watch>>,
    urgent: Arc<Notify>,
    started: Instant,
}

impl Service {
    /// Nothing panics while it holds the lock, so a poisoned one is still whole.
    fn watch(&self) -> MutexGuard<'_, Watch> {
        self.watch.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now_us(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    async fn run(self, machine: Here) {
        let mut every = tokio::time::interval(LOOK_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let (mut looks, mut failing) = (0u32, false);
        loop {
            every.tick().await;
            if looks.is_multiple_of(GATHER_EVERY)
                && let Err(error) = machine.workload.gather()
            {
                eprintln!("headroom: cannot gather the workload: {error}");
            }
            looks = looks.wrapping_add(1);
            let looked = self.watch().look(self.now_us(), &machine);
            match looked {
                Ok(true) => self.urgent.notify_waiters(),
                Ok(false) => {}
                Err(ref error) if !failing => eprintln!("headroom: cannot look: {error}"),
                Err(_) => {}
            }
            failing = looked.is_err();
        }
    }
}

#[tonic::async_trait]
impl Agent for Service {
    async fn exchange(&self, request: Request<Orders>) -> Result<Response<Seen>, Status> {
        let orders = request.into_inner();
        let urgent = self.urgent.notified();
        tokio::pin!(urgent);
        // From here on nothing urgent is missed, even before the wait begins.
        urgent.as_mut().enable();
        self.watch().told(self.now_us(), orders);
        let wait = Duration::from_millis(orders.wait_ms.into()).min(LONGEST_WAIT);
        if !wait.is_zero() {
            let _ = tokio::time::timeout(wait, urgent).await;
        }
        let seen = self.watch().seen;
        Ok(Response::new(seen))
    }
}

#[tonic::async_trait]
impl Guest for Service {
    async fn configure(&self, _: Request<ConfigureRequest>) -> Result<Response<ConfigureAnswer>, Status> {
        // Its bounds are the controller's business: the config is read there, from the control API.
        Ok(Response::new(ConfigureAnswer { configured: true }))
    }

    async fn hook(&self, request: Request<HookRequest>) -> Result<Response<HookAnswer>, Status> {
        if matches!(request.into_inner().moment(), Hook::AfterStartFromPoint | Hook::AfterWake) {
            self.watch().lives_again();
            self.urgent.notify_waiters();
        }
        Ok(Response::new(HookAnswer { done: true }))
    }
}

/// The agent has to run exactly when nothing else can: ahead of the workload, and never the one that is killed.
fn go_first() {
    if let Err(error) = rustix::process::setpriority_process(None, -20) {
        eprintln!("headroom: runs at the workload's own priority: {error}");
    }
    if let Err(error) = std::fs::write("/proc/self/oom_score_adj", "-1000") {
        eprintln!("headroom: may be killed for want of memory: {error}");
    }
}

fn workload() -> io::Result<Workload> {
    let at = Path::new(CGROUPS);
    std::fs::create_dir_all(at)?;
    if !at.join("cgroup.procs").exists() {
        mount(c"headroom", at, c"cgroup2", MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC, None)?;
    }
    Workload::open(at)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args().next_back().ok_or("init names the socket as the last argument")?;
    match std::fs::remove_file(&socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&socket)?;
    go_first();
    let service = Service { watch: Arc::default(), urgent: Arc::default(), started: Instant::now() };
    let machine = Here {
        workload: workload()?,
        base_mib: kernel::started_with(Path::new(FIRMWARE))?,
        given: Cell::default(),
        unnamed: RefCell::default(),
        started: service.started,
    };
    tokio::spawn(service.clone().run(machine));
    println!("headroom: the agent listens on {socket}");
    tonic::transport::Server::builder()
        .add_service(GuestServer::new(service.clone()))
        .add_service(AgentServer::new(service))
        .serve_with_incoming(UnixListenerStream::new(listener))
        .await?;
    Ok(())
}
