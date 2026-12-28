#![allow(dead_code)]

use std::sync::Mutex;

use cog_core::{RoundEvents, RoundOpened, SFError, SFResult};

/// 内存里的一本事件流轮次：判据只问「有没有开着的一轮、批次是什么」。
#[derive(Default)]
pub struct MemoryRoundEvents {
    current: Mutex<Option<RoundOpened>>,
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
        let mut current = self
            .current
            .lock()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        if let Some(open) = current.as_ref() {
            if open.round != round.round {
                return Err(SFError::Environment {
                    cause: cog_core::contract::outcome::FailureCause::RoundBusy,
                    reason: format!("round {} is still open", open.round),
                });
            }
            return Ok(());
        }
        *current = Some(round.clone());
        Ok(())
    }

    async fn current(&self) -> SFResult<Option<RoundOpened>> {
        Ok(self
            .current
            .lock()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?
            .clone())
    }

    async fn close(&self, round: &str, _actor: &str) -> SFResult<()> {
        let mut current = self
            .current
            .lock()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        if current.as_ref().is_some_and(|open| open.round == round) {
            *current = None;
        }
        Ok(())
    }
}
