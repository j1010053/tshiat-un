//! executor:`Program` × `Word` → 推導(每規則一 commit,執行語意 §1)。
//!
//! 同一規則的多語句共享同一次 Parallel Match(B5):全部在凍結前狀態上
//! 求 Action,合為一個 commit。VerbClass 依語句組成歸類(讀韻律結構者 Query)。
//! `level` 標記(P3)在 M0 僅記錄,不改變執行(全部視為 word-level 逐序跑)。

use tshiatun_core::diag::{self, Diag};
use tshiatun_core::lifecycle::{run, Action, EngineError, VerbClass};
use tshiatun_core::repr::invariant::InvariantIssue;
use tshiatun_core::repr::word::Word;
use tshiatun_core::verbs;

use crate::lower::{LoweredRule, LoweredStmt, Program};

/// 一條規則 commit 後的紀錄(快照序列的一格)。
#[derive(Debug, Clone)]
pub struct StepRecord {
    pub rule: String,
    pub word: Word,
    pub issues: Vec<InvariantIssue>,
    /// 分級診斷(B9):Validation 映射 + 規則層事件(B8 noop、lazy 重剖標記)。
    pub diags: Vec<Diag>,
}

fn stmt_actions(p: &Program, w: &Word, s: &LoweredStmt) -> Result<Vec<Action>, EngineError> {
    match s {
        LoweredStmt::InsertFloatingNear {
            tier,
            val,
            test,
            probe,
        } => verbs::insert_floating_near(w, *tier, *val, *test, *probe),
        LoweredStmt::Dock { tier, strategy } => verbs::dock(w, *tier, *strategy),
        LoweredStmt::Fill { tier, val } => verbs::fill(w, *tier, *val),
        LoweredStmt::MergeAdjacentEqual { tier } => verbs::merge_adjacent_equal(w, *tier),
        LoweredStmt::Spread {
            tier,
            val,
            ward,
            blocked_by,
            within,
            through,
            on_conflict,
        } => verbs::spread(
            w,
            *tier,
            *val,
            *ward,
            *blocked_by,
            *within,
            *through,
            *on_conflict,
        ),
        LoweredStmt::Shift { tier, n, ward } => verbs::shift(w, *tier, *n, *ward),
        LoweredStmt::DominateEmpty { level, class, ward } => {
            verbs::dominate_empty(w, *level, class, *ward)
        }
        LoweredStmt::SequenceRewrite {
            expressions,
            filter,
        } => {
            verbs::rewrite_sequence(w, &p.env.inv, expressions, filter.as_ref())
        }
        LoweredStmt::ScanAssoc {
            tier,
            along,
            dir,
            over,
            val,
            sel,
        } => tshiatun_core::scan::assoc_at(w, *tier, *along, *dir, *over, *val, *sel),
        LoweredStmt::ScanValueRewrite {
            tier,
            along,
            dir,
            over,
            from,
            to,
            pre,
        } => tshiatun_core::scan::value_rewrite(w, *tier, *along, *dir, *over, *from, *to, *pre),
    }
}

fn class_of(rule: &LoweredRule) -> VerbClass {
    // repair 類(dominate/release)不觸發 reparse(A3);全 repair 規則 → Repair
    if !rule.stmts.is_empty()
        && rule
            .stmts
            .iter()
            .all(|s| matches!(s, LoweredStmt::DominateEmpty { .. }))
    {
        return VerbClass::Repair;
    }
    let reads_prosody = rule.stmts.iter().any(|s| {
        matches!(
            s,
            LoweredStmt::InsertFloatingNear { .. }
                | LoweredStmt::Dock { .. }
                | LoweredStmt::Fill { .. }
                | LoweredStmt::Spread { .. }
                | LoweredStmt::Shift { .. }
                | LoweredStmt::SequenceRewrite { .. }
                | LoweredStmt::ScanAssoc { .. }
                | LoweredStmt::ScanValueRewrite { .. }
        )
    });
    if reads_prosody {
        VerbClass::Query
    } else {
        VerbClass::Melodic
    }
}

/// 末端拼讀(檔內有 `Spell-out:` 宣告時;C11 純函數)。
pub fn surface(p: &Program, w: &Word) -> Option<Result<String, EngineError>> {
    p.spellout
        .as_ref()
        .map(|spec| tshiatun_core::spellout::spell_out(w, &p.env, spec))
}

/// 對單詞跑整個規則序列;回傳每規則 commit 後的快照紀錄。
pub fn run_program(p: &Program, input: Word) -> Result<Vec<StepRecord>, EngineError> {
    const PROPAGATION_LIMIT: usize = 1_024;
    let mut w = input;
    let mut records = Vec::with_capacity(p.rules.len());
    for rule in &p.rules {
        let mut seen = vec![w.clone()];
        let mut iteration = 0usize;
        let mut noop = true;
        let mut reparse_pending = false;
        let final_issues = loop {
            // B5:同規則各語句共享當次凍結快照；propagate 只在 commit 後開下一輪。
            let mut actions = Vec::new();
            for s in &rule.stmts {
                actions.extend(stmt_actions(p, &w, s)?);
            }
            noop &= actions.is_empty();
            let out = run(&w, &actions, class_of(rule))?;
            let issues = out.issues;
            reparse_pending |= out.reparse_pending;
            let next = out.word;
            iteration += 1;
            if !rule.propagate || next == w {
                w = next;
                break issues;
            }
            if iteration >= PROPAGATION_LIMIT {
                return Err(EngineError::PropagationLimit {
                    rule: rule.name.clone(),
                    limit: PROPAGATION_LIMIT,
                });
            }
            if seen.contains(&next) {
                return Err(EngineError::PropagationCycle {
                    rule: rule.name.clone(),
                    steps: iteration,
                });
            }
            seen.push(next.clone());
            w = next;
        };
        let mut diags = diag::from_issues(&final_issues);
        if noop {
            diags.push(Diag::info(format!("rule {}: no applicable target (noop)", rule.name))); // B8
        }
        if reparse_pending {
            diags.push(Diag::info(format!("rule {}: lazy reparse pending", rule.name)));
        }
        records.push(StepRecord {
            rule: rule.name.clone(),
            word: w.clone(),
            issues: final_issues,
            diags,
        });
    }
    Ok(records)
}
