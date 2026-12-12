//! The ring of output buffers: the glass pass draws a frame into a free one, the display holds one until the next flip, and
//! WPE reports a buffer free (`buffer-released`) when it is replaced on the display.

/// Which of a fixed set of buffers (identified by their address) are in use.
#[derive(Debug, Default)]
pub struct Ring {
    ids: Vec<usize>,
    busy: Vec<bool>,
}

impl Ring {
    pub fn new(ids: Vec<usize>) -> Ring {
        let busy = vec![false; ids.len()];
        Ring { ids, busy }
    }

    /// Takes a free buffer; None when all are in use.
    pub fn acquire(&mut self) -> Option<usize> {
        let slot = self.busy.iter().position(|b| !b)?;
        self.busy[slot] = true;
        Some(slot)
    }

    /// The buffer of the slot is free again (a frame that was not shown, or the display released it).
    pub fn release_slot(&mut self, slot: usize) {
        if let Some(b) = self.busy.get_mut(slot) {
            *b = false;
        }
    }

    /// The buffer with this address is free again; false for an address that is not one of the ring's.
    pub fn release_id(&mut self, id: usize) -> bool {
        match self.ids.iter().position(|i| *i == id) {
            Some(slot) => {
                self.busy[slot] = false;
                true
            }
            None => false,
        }
    }

    #[cfg(test)]
    pub fn id(&self, slot: usize) -> usize {
        self.ids[slot]
    }

    #[cfg(test)]
    pub fn busy_count(&self) -> usize {
        self.busy.iter().filter(|b| **b).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_handed_out_until_none_is_free_and_come_back_when_released() {
        let mut ring = Ring::new(vec![10, 20, 30]);
        assert_eq!((ring.acquire(), ring.acquire(), ring.acquire()), (Some(0), Some(1), Some(2)));
        assert_eq!(ring.acquire(), None);
        assert!(ring.release_id(20));
        assert_eq!(ring.busy_count(), 2);
        assert_eq!(ring.acquire(), Some(1));
        assert_eq!(ring.id(1), 20);
    }

    #[test]
    fn a_buffer_that_is_not_the_rings_is_ignored_and_a_slot_can_be_given_back() {
        let mut ring = Ring::new(vec![10, 20]);
        let slot = ring.acquire().unwrap();
        assert!(!ring.release_id(99));
        assert_eq!(ring.busy_count(), 1);
        ring.release_slot(slot);
        ring.release_slot(7);
        assert_eq!(ring.busy_count(), 0);
    }
}
