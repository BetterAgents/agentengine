//! Development only. Record the one guest's deliveries and view, never a copy of the host world.
use super::{Guest, HOST, Multiplayer, NetPlay, PeerId, Plan, Wire};
use crate::net::{Owner, plan::Names};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::Link;
use agentengine_reflect::Component;
use agentengine_sim::StateHash;
use agentengine_world::{Transform, Transform2};
use serde_json::{Value, json};
use std::fmt::Write;

const LIMIT: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Trace {
    pub peer: PeerId,
    sent: Vec<Value>,
    received: Vec<Value>,
    decision: Value,
    frames: Vec<String>,
    bytes: usize,
    played: bool,
}

fn digest(packet: &[u8]) -> String {
    let mut hash = StateHash::new();
    hash.bytes(packet);
    format!("{:016x}", hash.finish())
}
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        write!(out, "{byte:02x}").expect("to a string");
    }
    out
}

impl Trace {
    pub fn send(
        trace: &mut Option<Self>,
        id: PeerId,
        link: &mut Link,
        now: Tick,
        packet: Vec<u8>,
        input: bool,
    ) -> Result {
        let Some(trace) = trace.as_mut().filter(|t| t.peer == id) else {
            return link.send(now, packet);
        };
        let mut event = json!({"hash":digest(&packet)});
        if input {
            event["input"] = hex(&packet).into();
        }
        let delivery = link.schedule(now, packet)?;
        event["copies"] = delivery.copies.into();
        if delivery.copies > 0 {
            event["at"] = delivery.at.0.into();
        }
        trace.sent.push(event);
        Ok(())
    }
    pub fn arrived(trace: &mut Option<Self>, id: PeerId, lane: &str, packet: &[u8]) {
        if let Some(t) = trace.as_mut().filter(|t| t.peer == id) {
            t.received.push(json!([lane, digest(packet)]));
        }
    }
    pub fn decided<I: Wire>(&mut self, id: PeerId, input: &I, missing: bool) -> Result {
        if self.peer == id {
            let mut bytes = Vec::new();
            input.write(&mut bytes)?;
            self.decision = json!({"missing":missing,"input":hex(&bytes)});
        }
        Ok(())
    }

    pub fn finish<G: Multiplayer>(&mut self, tick: Tick, guest: Option<&Guest<G>>, plan: &Plan<G>) -> Result {
        let mut row = json!({"tick":tick.0,"peer":self.peer});
        if let Some(guest) = guest {
            self.played = true;
            let client = &guest.client;
            let p = client.motion.stats();
            row["objects"] = objects(guest, plan)?;
            row["confirmed"] = json!(client.confirmed.map(|t| t.0));
            row["shown"] = client.vis.shown.into();
            row["lead"] = guest.lead.into();
            row["predicted"] = json!(p.predicted.map(|t| t.0));
            row["corrections"] = p.corrections.into();
            row["replayed"] = p.replayed.into();
            row["resyncs"] = p.resyncs.into();
            row["underruns"] = client.vis.underruns.into();
            row["decision"] = self.decision.take();
            row["sent"] = Value::Array(std::mem::take(&mut self.sent));
            row["received"] = Value::Array(std::mem::take(&mut self.received));
        }
        let line = row.to_string();
        self.bytes += line.len() + 1;
        if self.bytes > LIMIT {
            return Err(Fault::new("the guest trace exceeds 8 MiB")
                .fix("record a shorter test, or leave out trace to run without recording guest traffic"));
        }
        self.frames.push(line);
        Ok(())
    }
}

fn objects<G: Multiplayer>(guest: &Guest<G>, plan: &Plan<G>) -> Result<Value> {
    let mut out = json!({});
    let session = &guest.play.host.session;
    let Some(world) = session.world() else { return Ok(out) };
    let replica = &guest.client.replica;
    let names: Names = replica.local.iter().map(|(&id, &e)| (e, id)).collect();
    for (&id, &e) in &replica.local {
        let kind = &plan.kinds[replica.kinds[&id] as usize];
        let owner = world.get::<Owner>(e).map(|o| o.0);
        let mut fields = json!({});
        let mut item = json!({"kind":kind.marker,"owner":owner});
        for f in &kind.fields {
            if f.private && owner != Some(guest.client.id) {
                continue;
            }
            fields[f.name] = digest(&(f.encode)(world, e, &names)?).into();
            if f.name == Transform::NAME {
                let pose = session.places.local(world, e, 1.);
                item["display"] = json!([pose.position.x, pose.position.y, pose.position.z]);
            } else if f.name == Transform2::NAME {
                let pose = session.places.flat(world, e, 1.);
                item["display"] = json!([pose.position.x, pose.position.y]);
            }
        }
        item["fields"] = fields;
        if guest.client.motion.entity() == Some(e) {
            let offset = guest.client.vis.displacement(e);
            item["offset"] = json!([offset.x, offset.y, offset.z]);
        }
        out[id.to_string()] = item;
    }
    Ok(out)
}

impl<G: Multiplayer> NetPlay<G> {
    /// Start an 8 MiB maximum diagnostic trace of one guest, including a guest joining later.
    /// Each step records its input bytes, packet outcomes, decision and visible field hashes.
    pub fn trace(&mut self, peer: PeerId) -> Result<&mut Self> {
        if peer <= HOST {
            return Err(
                Fault::new("only a guest has a network trace").fix("use peer 2 or later, or record the host replay")
            );
        }
        self.trace = Some(Trace { peer, ..Trace::default() });
        Ok(self)
    }
    /// Whether the selected guest has been present in a recorded tick.
    pub fn traced(&self) -> bool {
        self.trace.as_ref().is_some_and(|t| t.played)
    }
    /// One JSON line per tick since tracing started, in order. A disconnected peer has only a tick and id.
    pub fn frames(&self) -> &[String] {
        self.trace.as_ref().map_or(&[], |trace| &trace.frames)
    }
}
