use crate::translate::ContextTurn;
use std::collections::VecDeque;

/// Bounded FIFO ring buffer holding recent dialogue turns for prompt continuity.
#[derive(Debug, Clone)]
pub struct ContextBuffer {
    max_turns: usize,
    turns: VecDeque<ContextTurn>,
}

impl ContextBuffer {
    pub fn new(max_turns: usize) -> Self {
        Self {
            max_turns,
            turns: VecDeque::with_capacity(max_turns),
        }
    }

    pub fn push(&mut self, source: String, translated: String) {
        if self.max_turns == 0 {
            return;
        }
        if self.turns.len() >= self.max_turns {
            self.turns.pop_front();
        }
        self.turns.push_back(ContextTurn { source, translated });
    }

    pub fn snapshot(&self) -> Vec<ContextTurn> {
        self.turns.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.turns.clear();
    }

    pub fn len(&self) -> usize {
        self.turns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_turns_and_clears() {
        let mut buf = ContextBuffer::new(2);
        buf.push("s1".into(), "t1".into());
        buf.push("s2".into(), "t2".into());
        buf.push("s3".into(), "t3".into());

        let snap = buf.snapshot();
        assert_eq!(buf.len(), 2);
        assert_eq!(snap[0].source, "s2");
        assert_eq!(snap[1].source, "s3");

        buf.clear();
        assert!(buf.is_empty());
        assert_eq!(buf.snapshot().len(), 0);
    }
}
