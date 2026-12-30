//! Ordered voice controls. A roster revision identifies occupants. A request
//! number identifies one edit by the listener. The host can revoke or restore
//! permission several times between two edits, so replies have their own order.
use super::{Fault, PeerId, Pipe, Result, Wire, malformed};
use agentengine_net::{
    VOICE, message,
    peer::{VoiceGrant, VoiceRoster},
};

message! {
    #[derive(Clone, Copy, Default)]
    pub(super) struct Request {
        revision: u64,
        transaction: u64,
        listen: u8,
        block: u8,
    }
}

message! {
    struct Reply {
        transaction: u64,
        order: u64,
        grant: VoiceGrant,
        audience: Option<u8>,
    }
}

fn write(value: &impl Wire) -> Result<Vec<u8>> {
    let mut packet = vec![VOICE];
    value.write(&mut packet)?;
    Ok(packet)
}

fn read<T: Wire>(mut packet: &[u8]) -> Result<T> {
    if u8::read(&mut packet)? != VOICE {
        return Err(malformed());
    }
    let value = T::read(&mut packet)?;
    if !packet.is_empty() {
        return Err(malformed());
    }
    Ok(value)
}

/// Host side. Lives and dies with a single authenticated pipe.
#[derive(Default)]
pub(super) struct Registration {
    pub fault: Option<Fault>,
    pub announced: u64,
    pub confirmed: Request,
    pending: Option<Request>,
    transaction: u64,
    order: u64,
    replied: Option<(u64, u8, Option<u8>)>,
}

impl Registration {
    /// Take at most one edit per member per update. Leave the next edit
    /// on the reliable stream until this one has had its own reply.
    pub fn receive(&mut self, packet: &[u8]) -> Result {
        let request: Request = read(packet)?;
        if request.revision == 0
            || request.revision > self.announced
            || self.transaction.checked_add(1) != Some(request.transaction)
            || request.listen & request.block != 0
            || self.pending.is_some()
        {
            return Err(malformed());
        }
        self.transaction = request.transaction;
        self.pending = Some(request);
        Ok(())
    }

    pub fn pending(&mut self, roster: &VoiceRoster, peer: PeerId) -> Result<Option<Request>> {
        let Some(request) = self.pending.take() else { return Ok(None) };
        if request.revision < roster.revision {
            return Ok(None);
        }
        let mask = request.listen | request.block;
        if request.revision != roster.revision
            || roster.peers.iter().enumerate().any(|(slot, &id)| mask & (1 << slot) != 0 && (id == 0 || id == peer))
        {
            return Err(malformed());
        }
        Ok(Some(request))
    }

    /// Reply to every edit and to effective changes caused by the game or
    /// other guests. Comparing whole grants would send a new expiry every tick.
    pub fn update(&mut self, pipe: &mut Pipe, grant: VoiceGrant, audience: Option<u8>) -> Result {
        let transaction = self.confirmed.transaction;
        let next = (transaction, grant.allowed, audience);
        if grant.revision == self.announced && self.confirmed.revision == self.announced && self.replied != Some(next) {
            self.order = self.order.checked_add(1).ok_or_else(malformed)?;
            pipe.control(write(&Reply { transaction, order: self.order, grant, audience })?)?;
            self.replied = Some(next);
        }
        Ok(())
    }
}

/// Guest side. An old grant cannot answer a newer request, even for the
/// same roster and a pair of rapid edits which restore the original mask.
#[derive(Clone, Copy, Default)]
pub(super) struct Requests {
    sent: Request,
    order: u64,
}

impl Requests {
    pub fn change(&mut self, revision: u64, listen: u8, block: u8) -> Result<Option<Vec<u8>>> {
        if (revision, listen, block) == (self.sent.revision, self.sent.listen, self.sent.block) {
            return Ok(None);
        }
        let transaction = self.sent.transaction.checked_add(1).ok_or_else(malformed)?;
        self.sent = Request { revision, transaction, listen, block };
        write(&self.sent).map(Some)
    }

    pub fn reply(&mut self, packet: &[u8], local: PeerId) -> Result<Option<(VoiceGrant, Option<u8>)>> {
        let Reply { transaction, order, grant, audience } = read(packet)?;
        if order == 0 || transaction == 0 || grant.listener != local {
            return Err(malformed());
        }
        if order <= self.order {
            return Ok(None);
        }
        if self.order.checked_add(1) != Some(order)
            || transaction > self.sent.transaction
            || grant.revision > self.sent.revision
        {
            return Err(malformed());
        }
        self.order = order;
        if grant.revision != self.sent.revision || transaction != self.sent.transaction {
            return Ok(None);
        }
        if grant.allowed & !self.sent.listen != 0 {
            return Err(malformed());
        }
        Ok(Some((grant, audience)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_bound_to_the_roster_and_the_admitted_listener() -> Result {
        let mut guest = Requests::default();
        let mut member = Registration { announced: 9, ..Default::default() };
        let first = guest.change(9, 1, 0)?.unwrap();
        for n in 0..first.len() {
            assert!(member.receive(&first[..n]).is_err());
        }
        let mut extra = first.clone();
        extra.push(0);
        assert!(member.receive(&extra).is_err());
        member.receive(&first)?;
        let roster = VoiceRoster { revision: 9, peers: [1, 0, 300, 0, 0, 0, 0, 0], ..Default::default() };
        assert_eq!(member.pending(&roster, 300)?.unwrap().listen, 1);
        assert!(member.receive(&first).is_err());
        member.receive(&guest.change(9, 4, 0)?.unwrap())?;
        assert!(member.pending(&roster, 300).is_err());
        member.receive(&guest.change(9, 2, 0)?.unwrap())?;
        assert!(member.pending(&roster, 300).is_err());
        member.receive(&guest.change(9, 0, 1)?.unwrap())?;
        assert!(member.pending(&VoiceRoster { revision: 10, ..roster }, 300)?.is_none());
        Ok(())
    }

    #[test]
    fn obsolete_duplicate_and_missing_replies_cannot_grant_permission() -> Result {
        let mut guest = Requests::default();
        let reply = |order, transaction, revision, listener, allowed| {
            write(&Reply {
                order,
                transaction,
                grant: VoiceGrant { revision, listener, allowed, ..Default::default() },
                audience: None,
            })
        };
        guest.change(1, 1, 0)?;
        guest.change(1, 0, 1)?;
        guest.change(1, 1, 0)?;
        assert!(guest.reply(&reply(1, 1, 1, 300, 1)?, 300)?.is_none());
        assert!(guest.reply(&reply(2, 2, 1, 300, 0)?, 300)?.is_none());
        assert!(guest.reply(&reply(4, 3, 1, 300, 1)?, 300).is_err());
        assert!(guest.reply(&reply(3, 3, 1, 301, 1)?, 300).is_err());
        let granted = reply(3, 3, 1, 300, 1)?;
        assert_eq!(guest.reply(&granted, 300)?.unwrap().0.allowed, 1);
        assert_eq!(guest.reply(&reply(4, 3, 1, 300, 0)?, 300)?.unwrap().0.allowed, 0);
        assert!(guest.reply(&granted, 300)?.is_none());
        guest.change(2, 1, 0)?;
        assert!(guest.reply(&reply(5, 3, 1, 300, 1)?, 300)?.is_none());
        assert_eq!(guest.reply(&reply(6, 4, 2, 300, 1)?, 300)?.unwrap().0.allowed, 1);
        Ok(())
    }
}
