#![allow(dead_code)]

use std::sync::Mutex;

use cog_core::{RoundEvents, RoundOpened, SFError, SFResult};

/// 内存里的一本事件流轮次：判据只问开放轮集合与批次是什么。
#[derive(Default)]
pub struct MemoryRoundEvents {
    open: Mutex<Vec<RoundOpened>>,
}

impl MemoryRoundEvents {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl RoundEvents for MemoryRoundEvents {
    fn writer(&self) -> &str {
        "memory-round-events"
    }

    async fn open(&self, round: &RoundOpened) -> SFResult<()> {
        let mut open = self
            .open
            .lock()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        if open.iter().any(|item| item.round == round.round) {
            return Ok(());
        }
        open.push(round.clone());
        Ok(())
    }

    async fn open_rounds(&self) -> SFResult<Vec<RoundOpened>> {
        Ok(self
            .open
            .lock()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?
            .clone())
    }

    async fn close(&self, round: &str, _actor: &str) -> SFResult<()> {
        let mut open = self
            .open
            .lock()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        open.retain(|item| item.round != round);
        Ok(())
    }
}
