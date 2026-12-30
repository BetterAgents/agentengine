use super::{Multiplayer, NetPlay, PeerId};
use crate::net::Traffic;
use agentengine_core::{Fault, Result};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Report {
    lines: Vec<String>,
    results: Vec<Value>,
    bytes: usize,
}

fn traffic(t: Traffic, reliable: u64) -> Value {
    json!({"bytes":t.bytes+reliable,"reliable_bytes":reliable,"sent":t.sent,
        "delivered":t.delivered,"lost":t.dropped,"duplicated":t.duplicated,"queued":t.queued})
}

impl Report {
    pub fn add(&mut self, line: String, data: Value) -> Result {
        self.bytes += line.len() + data.to_string().len();
        if self.bytes > 4 * 1024 * 1024 {
            return Err(
                Fault::new("the room report exceeds 4 MiB").fix("ask for a few state paths or run a shorter test")
            );
        }
        self.lines.push(line);
        self.results.push(data);
        Ok(())
    }

    pub fn stats<G: Multiplayer>(&mut self, room: &NetPlay<G>, only: Option<PeerId>) -> Result {
        let peers = only.map_or_else(|| room.peers().collect::<Vec<_>>(), |peer| vec![peer]);
        for peer in peers {
            let s = room.stats(peer)?;
            let rtt = s.uplink.delay_ms + s.downlink.delay_ms;
            let jitter = s.uplink.jitter_ms.max(s.downlink.jitter_ms);
            let up = traffic(s.to_host, s.reliable_to_host);
            let down = traffic(s.to_guest, s.reliable_to_guest);
            let (i, p) = (s.input, s.prediction);
            let data = json!({"peer":peer,"tick":room.tick().0,"route":"memory","rtt_ms":rtt,"jitter_ms":jitter,
                "lead":s.lead,"confirmed":s.confirmed.0,"shown":s.remote_tick.0,"degraded":s.degraded,
                "input":{"applied":i.applied,"substituted":i.missing,"late":i.late,"duplicates":i.duplicate,"stale":i.stale_grant,
                    "margin":i.arrival.margin},
                "to_host":up,"to_guest":down,"queued_reliable_bytes":s.queued_reliable_bytes,
                "waiting_roots":s.waiting_roots,"left_out":s.left_out,
                "obsolete":s.obsolete_snapshots,"underruns":s.underruns,
                "prediction":{"predicted":p.predicted.map(|t|t.0),"confirmed":p.confirmed.map(|t|t.0),
                    "corrections":p.corrections,"max_distance":s.max_correction_milli as f64/1000.,
                    "replayed":p.replayed,"deepest":p.deepest,"resyncs":p.resyncs,"last":p.last_replay,
                    "waiting":p.waiting,"unsupported":s.unsupported}});
            let line = format!(
                "peer {peer}  memory {rtt} ms ±{jitter}  confirmed {}  lead {}  late {}  substituted {}  bytes ↑{} ↓{}  queued {} packets + {} B  replay depth {}  corrections {} (max {:.3})  underruns {}  resyncs {}{}",
                s.confirmed.0,
                s.lead,
                i.late,
                i.missing,
                up["bytes"],
                down["bytes"],
                s.to_host.queued + s.to_guest.queued,
                s.queued_reliable_bytes,
                p.deepest,
                p.corrections,
                s.max_correction_milli as f64 / 1000.,
                s.underruns,
                p.resyncs,
                if s.unsupported {
                    "  prediction unavailable"
                } else if s.degraded {
                    "  degraded"
                } else if p.waiting {
                    "  waiting"
                } else {
                    ""
                }
            );
            let line = match (s.waiting_roots, s.left_out) {
                (0, 0) => line,
                (waiting, out) => format!("{line}  roots waiting {waiting}, left out {out}"),
            };
            self.add(line, json!({"stats":data}))?;
        }
        Ok(())
    }
    pub fn finish<G: Multiplayer>(mut self, room: &NetPlay<G>) -> Result<Value> {
        let peers: Vec<_> = room.peers().collect();
        let tick = room.tick().0;
        self.lines.push(format!("tick {tick}  peers {peers:?}"));
        Ok(json!({"text":self.lines,"results":self.results,"tick":tick,"peers":peers}))
    }
}
