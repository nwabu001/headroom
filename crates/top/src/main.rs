//! `headroom top`: every machine that Headroom sizes, as its agent sees it now.
//!
//! It asks each agent through the control API with the caller's own key, as `vx machine call` does, and only looks: it
//! does not renew the brake's lease, so watching a machine never changes how it is treated.

use std::error::Error;
use std::fmt::Write as _;
use std::time::Duration;

use headroom_proto::headroom::{Orders, Seen};
use prost::Message;
use tokio_stream::StreamExt;
use virtax::{Client, Machine, Phase};

const BAR: usize = 40;

async fn look(client: &Client, machine: &Machine) -> Result<Seen, Box<dyn Error>> {
    let orders = Orders { only_looks: true, ..Orders::default() }.encode_to_vec();
    let mut answers =
        client.machine(&machine.id).call("headroom", "/headroom.Agent/Exchange", tokio_stream::iter([orders])).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = answers.next().await {
        bytes.extend(chunk?);
    }
    Ok(Seen::decode(bytes.as_slice())?)
}

/// The machine's memory against the most it may have: `#` needed, `=` free or cache, `|` the brake, `.` not given.
fn bar(seen: &Seen, most_mib: u64) -> String {
    let at = |mib: u64| (mib as usize * BAR / most_mib.max(1) as usize).min(BAR);
    let (needs, total) = (at(seen.needs_mib), at(seen.total_mib));
    let brake = seen.brake_mib.map(|brake| at(brake).min(BAR - 1));
    (0..BAR)
        .map(|i| match i {
            _ if Some(i) == brake => '|',
            _ if i < needs => '#',
            _ if i < total => '=',
            _ => '.',
        })
        .collect()
}

fn row(machine: &Machine, seen: &Result<Seen, Box<dyn Error>>) -> String {
    let name = if machine.name.is_empty() { machine.id.as_str() } else { &machine.name };
    match seen {
        Err(error) => format!("{name:<16} {error}"),
        Ok(seen) => {
            let most = machine.shape.most.and_then(|most| most.memory).map_or(seen.total_mib, |most| most.get() >> 20);
            format!(
                "{name:<16} [{}] {:>5} of {:>5} MiB  {} cpu  braked {:>4}  killed {}",
                bar(seen, most),
                seen.needs_mib,
                seen.total_mib,
                seen.cpus,
                seen.braked,
                seen.killed
            )
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let once = match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["top"] => false,
        ["top", "--once"] => true,
        _ => return Err("usage: headroom top [--once]   (with VIRTAX_API and VIRTAX_API_KEY, as vx has them)".into()),
    };
    let client = Client::from_env().await?;
    loop {
        let mut page = String::new();
        for machine in client.machines().list().await? {
            let uses = machine.inside.iter().flat_map(|inside| &inside.services).any(|uses| uses.service == "headroom");
            if uses && machine.phase == Phase::Running {
                writeln!(page, "{}", row(&machine, &look(&client, &machine).await))?;
            }
        }
        if once {
            print!("{page}");
            return Ok(());
        }
        // Home, the page, and the rest of the screen cleared: no flicker.
        print!("\x1b[H{}\x1b[J", page.replace('\n', "\x1b[K\n"));
        std::io::Write::flush(&mut std::io::stdout())?;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_shows_need_room_brake_and_what_is_not_given() {
        let seen = Seen { total_mib: 2048, needs_mib: 1024, brake_mib: Some(1843), ..Seen::default() };
        let bar = bar(&seen, 4096);
        assert_eq!(bar.len(), BAR);
        assert_eq!(bar, format!("{}{}|{}{}", "#".repeat(10), "=".repeat(7), "==", ".".repeat(20)));
    }
}
