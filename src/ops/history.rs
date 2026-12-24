// src/ops/history.rs
// Reversible operation history (Undo / Redo) for mutating filesystem actions.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub enum UndoAction {
    CreateFile(PathBuf),
    CreateDir(PathBuf),
    Rename { from: PathBuf, to: PathBuf },
    Move { pairs: Vec<(PathBuf, PathBuf)> }, // (src, dest)
}

#[derive(Debug, Default)]
pub struct OperationHistory {
    undo_stack: Vec<UndoAction>,
    redo_stack: Vec<UndoAction>,
}

impl OperationHistory {
    pub fn record(&mut self, action: UndoAction) {
        self.undo_stack.push(action);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> anyhow::Result<Option<UndoAction>> {
        let Some(action) = self.undo_stack.pop() else {
            return Ok(None);
        };
        let res = match &action {
            UndoAction::CreateFile(p) => {
                if p.exists() { std::fs::remove_file(p)?; }
                Ok(())
            }
            UndoAction::CreateDir(p) => {
                if p.exists() { std::fs::remove_dir_all(p)?; }
                Ok(())
            }
            UndoAction::Rename { from, to } => std::fs::rename(to, from),
            UndoAction::Move { pairs } => {
                for (src, dest) in pairs.iter().rev() {
                    std::fs::rename(dest, src)?;
                }
                Ok(())
            }
        };
        match res {
            Ok(_) => {
                self.redo_stack.push(action.clone());
                Ok(Some(action))
            }
            Err(e) => {
                self.undo_stack.push(action);
                Err(e.into())
            }
        }
    }

    pub fn redo(&mut self) -> anyhow::Result<Option<UndoAction>> {
        let Some(action) = self.redo_stack.pop() else {
            return Ok(None);
        };
        let res = match &action {
            UndoAction::CreateFile(p) => {
                std::fs::OpenOptions::new().write(true).create_new(true).open(p).map(|_| ())
            }
            UndoAction::CreateDir(p) => std::fs::create_dir_all(p),
            UndoAction::Rename { from, to } => std::fs::rename(from, to),
            UndoAction::Move { pairs } => {
                for (src, dest) in pairs {
                    std::fs::rename(src, dest)?;
                }
                Ok(())
            }
        };
        match res {
            Ok(_) => {
                self.undo_stack.push(action.clone());
                Ok(Some(action))
            }
            Err(e) => {
                self.redo_stack.push(action);
                Err(e.into())
            }
        }
    }
}
