//! A queue entry owns one immutable version. Only its two source arrays count
//! against the upload budget. The geometry of each group has its own lifetime.
use super::*;
use std::sync::mpsc::TryRecvError;

#[cfg(test)]
mod tests;

pub(in crate::renderer) struct Upload {
    stage: Stage,
    bytes: usize,
}

enum Stage {
    Preparing(Option<jobs::Pending<Box<Transfer>>>),
    Copying(Box<Transfer>),
    Resident(Arc<Bank>),
}

struct Transfer {
    bank: Bank,
    packed: Packed,
    next: usize,
}

impl Upload {
    pub(in crate::renderer) fn start(a: &Assembly, features: Features) -> Self {
        let parts = a.slots().to_vec();
        // This version never grows. Keep holes, but reserve no spare slots.
        let capacity = parts.len().max(1);
        let mut bank = Bank::new(a, capacity);
        let job = jobs::Pending::spawn(move || {
            let packed = bank.fill(&parts, features);
            Box::new(Transfer { bank, packed, next: 0 })
        });
        Self { stage: Stage::Preparing(Some(job)), bytes: capacity * (size_of::<Instance>() + size_of::<[f32; 8]>()) }
    }

    /// Collect the worker without allocating either GPU buffer. Exact pictures wait.
    pub(in crate::renderer) fn finish(&mut self, gpu: &Gpu, wait: bool) -> Result<Option<usize>> {
        if let Stage::Preparing(pending) = &mut self.stage {
            let stopped = || Fault::new("Assembly worker stopped").fix("Restart the upload from the current assembly");
            let job = pending.take().ok_or_else(stopped)?;
            let transfer = if wait {
                job.collect()
            } else {
                match job.try_collect() {
                    Ok(done) => Some(done),
                    Err(TryRecvError::Empty) => {
                        *pending = Some(job);
                        return Ok(None);
                    }
                    Err(TryRecvError::Disconnected) => None,
                }
            }
            .ok_or_else(stopped)?;
            transfer.bank.check(gpu)?;
            self.stage = Stage::Copying(transfer);
        }
        Ok(Some(self.bytes))
    }

    /// Consecutive byte ranges over the instance rows followed by the bounds.
    /// A single range may end in the other buffer, even in the middle of a row.
    pub(in crate::renderer) fn write(&mut self, gpu: &Gpu, range: Range<usize>) -> Result<()> {
        let Stage::Copying(transfer) = &mut self.stage else {
            return Err(Fault::new("Assembly has no pending bytes to copy")
                .fix("Wait for preparation and stop after the final range"));
        };
        if range.start != transfer.next
            || range.is_empty()
            || range.end > self.bytes
            || !range.end.is_multiple_of(COPY_BUFFER_ALIGNMENT as usize)
        {
            return Err(Fault::new(format!("Invalid assembly upload range {range:?}"))
                .fix(format!("Write a nonempty four-byte aligned range from {} up to {}", transfer.next, self.bytes)));
        }
        gpu.check()?;
        let arrays = transfer.packed.arrays();
        if transfer.bank.buffers.is_none() {
            let allocate = |label, bytes: &[u8]| {
                let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
                #[cfg(test)]
                let usage = usage | BufferUsages::COPY_SRC;
                gpu.device.create_buffer(&BufferDescriptor {
                    label: Some(label),
                    size: bytes.len() as u64,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let buffers = [allocate("assembly", arrays[0]), allocate("bounds", arrays[1])];
            gpu.check()?;
            transfer.bank.buffers = Some(buffers);
        }
        let mut base = 0;
        let buffers = transfer.bank.buffers.as_ref().expect("allocated on first range");
        for (buffer, bytes) in buffers.iter().zip(arrays) {
            let start = range.start.saturating_sub(base);
            let end = range.end.saturating_sub(base).min(bytes.len());
            if start < end {
                gpu.queue.write_buffer(buffer, start as u64, &bytes[start..end]);
            }
            base += bytes.len();
        }
        gpu.check()?;
        transfer.next = range.end;
        if range.end == self.bytes {
            // Drop the packed arrays now. All views share the bank and its slot metadata.
            self.stage = Stage::Resident(Arc::new(std::mem::take(&mut transfer.bank)));
        }
        Ok(())
    }

    pub(super) fn resident(&self) -> Option<&Arc<Bank>> {
        match &self.stage {
            Stage::Resident(bank) => Some(bank),
            _ => None,
        }
    }
}
