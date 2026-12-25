//! Calls the agent inside a machine, through the worker the controller runs beside. The worker carries the call
//! between the host and the machine's init: neither side opens a network port, and the machine's network is not used.

use std::io;

use headroom_policy::sizing::{Report, Trial};
use headroom_proto::headroom::{self as wire, Orders, Seen};
use headroom_proto::virtax::cluster::hosted_client::HostedClient;
use headroom_proto::virtax::cluster::{HostedCallRequest, HostedCallStart, HostedChunk, hosted_call_request::Request};
use hyper_util::rt::TokioIo;
use prost::Message;
use tokio::net::UnixStream;
use tonic::Status;
use tonic::transport::{Channel, Endpoint, Uri};

use crate::config::SERVICE;

pub const EXCHANGE: &str = "/headroom.Agent/Exchange";

/// The worker's socket, connected to when it is first used and again whenever the worker has restarted.
pub fn worker(socket: String) -> Result<HostedClient<Channel>, tonic::transport::Error> {
    let connect = tower::service_fn(move |_: Uri| {
        let socket = socket.clone();
        async move { Ok::<_, io::Error>(TokioIo::new(UnixStream::connect(socket).await?)) }
    });
    // The address is never used, only its form.
    Ok(HostedClient::new(Endpoint::try_from("http://worker")?.connect_with_connector_lazy(connect)))
}

pub async fn exchange(worker: &mut HostedClient<Channel>, machine: &str, orders: &Orders) -> Result<Seen, Status> {
    let start = HostedCallStart { machine: machine.into(), service: SERVICE.into(), method: EXCHANGE.into() };
    let said = [Request::Start(start), Request::Chunk(HostedChunk { bytes: orders.encode_to_vec() })];
    let said = said.map(|request| HostedCallRequest { request: Some(request) });
    let mut answers = worker.call(tokio_stream::iter(said)).await?.into_inner();
    let mut bytes = Vec::new();
    while let Some(chunk) = answers.message().await? {
        bytes.extend(chunk.bytes);
    }
    Seen::decode(bytes.as_slice()).map_err(|error| Status::internal(format!("the agent's answer: {error}")))
}

/// What happened between two looks at one life of a machine.
#[must_use]
pub fn report(before: &Seen, now: &Seen) -> Report {
    let over = now.at_us.saturating_sub(before.at_us).max(1) as f64;
    let rate = |was: u64, is: u64| is.saturating_sub(was) as f64 / over;
    Report {
        total_mib: now.total_mib,
        needs_mib: now.needs_mib,
        braked: now.braked > before.braked,
        cpus: now.cpus,
        busy: rate(before.busy_us, now.busy_us),
        waiting: rate(before.waiting_us, now.waiting_us),
        trial: match now.trial() {
            wire::Trial::None => Trial::None,
            wire::Trial::Running => Trial::Running,
            wire::Trial::Held => Trial::Held(now.trial_mib),
            wire::Trial::Failed => Trial::Failed,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_by_the_agent_s_own_clock() {
        let before = Seen { at_us: 1_000_000, busy_us: 500_000, waiting_us: 0, braked: 3, ..Seen::default() };
        let now = Seen { at_us: 1_200_000, busy_us: 700_000, waiting_us: 100_000, braked: 4, cpus: 1, ..before };
        let report = report(&before, &now);
        assert!((report.busy - 1.0).abs() < 1e-9 && (report.waiting - 0.5).abs() < 1e-9 && report.braked);
    }

    /// Taking a processor away takes its counters away too: the sums fall.
    #[test]
    fn counters_that_fall_are_no_time_at_all() {
        let before = Seen { at_us: 1, busy_us: 900, ..Seen::default() };
        let now = Seen { at_us: 2, busy_us: 100, ..Seen::default() };
        assert!(report(&before, &now).busy.abs() < 1e-9);
    }
}
