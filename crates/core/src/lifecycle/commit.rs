//! Commit(執行語意 §1 步驟 3):把一批 `Action` **一次**寫入凍結快照,產生新 `Word`。
//!
//! 這是**唯一**改變表徵的地方(單一資訊源)。核心保證:
//! - **凍結語意**:所有 Action 的索引(`seq_idx`/`at`/`node`)都指向**套用前**的狀態;
//!   commit 內不讓先套的 Action 位移後套 Action 的索引(parallel 不自我餵食,B5)。
//! - **重建收攏**:同 tier 的 `Delete` 造成的序列空洞,於重建階段一次收攏;`Associate`/`Delink`
//!   在收攏前以前狀態索引就地改邊,故三者索引一致(I10)。
//! - **韻律穩定**:`Dominate`/`Release` 只擴縮既有節點 Span、不增刪節點,`AnchorRef` 索引不變(I10)。
//! - **跨層連鎖**:音段增刪(`SegDelete`/`SegInsert`)改變骨架長度,故最後才跑,
//!   一次重編上層 Span、型態括號與旋律 link,並標記 stale(I13)。

use crate::repr::melody::{Autoseg, Links};
use crate::repr::prosody::{AnchorRef, Level, Span};
use crate::repr::word::{Seg, Word};

use super::action::{Action, InsertAffinity};
use super::error::EngineError;

/// 在凍結快照 `before` 上套用 `actions`,回傳新 `Word`。任一 Action 索引越界 → `EngineError`。
pub fn commit(before: &Word, actions: &[Action]) -> Result<Word, EngineError> {
    // I1:快照 = clone。全部 Action 以前狀態索引；SegRewrite(長度不變,I12)、
    // 韻律與旋律先套用，SegDelete 的跨層連鎖(I13)最後跑並重映射一切。
    let mut after = before.clone();
    apply_segmental(&mut after, actions)?;
    apply_prosodic(&mut after, actions)?;
    apply_melodic(&mut after, actions)?;
    let seg_map = apply_seg_deletes(&mut after, actions)?;
    apply_seg_inserts(&mut after, actions, seg_map.as_deref())?;
    Ok(after)
}

/// SegDelete 連鎖(I13):骨架移除 → Span 平移 → 空節點政策(mora keep-empty、
/// 其餘 delete)→ 無核心音節清理 → 孤兒空莫拉清理 → 旋律 links 重映射
/// (錨點消失 = on-anchor-loss float,D14;序列原位不動,D6)→ stale 標記。
fn lower_span_to_segments(word: &Word, lower: Level, span: Span) -> Option<(u32, u32)> {
    if span.lo == span.hi {
        let boundary = if span.lo < word.anchor_count(lower) as u32 {
            anchor_segment_span(word, AnchorRef::new(lower, span.lo))?.0
        } else if span.lo > 0 {
            anchor_segment_span(word, AnchorRef::new(lower, span.lo - 1))?.1
        } else {
            0
        };
        return Some((boundary, boundary));
    }

    let mut result: Option<(u32, u32)> = None;
    for index in span.lo..span.hi {
        let (lo, hi) = anchor_segment_span(word, AnchorRef::new(lower, index))?;
        result = Some(match result {
            Some((old_lo, old_hi)) => (old_lo.min(lo), old_hi.max(hi)),
            None => (lo, hi),
        });
    }
    result
}

pub(crate) fn anchor_segment_span(word: &Word, anchor: AnchorRef) -> Option<(u32, u32)> {
    match anchor.level {
        Level::Segment => ((anchor.index as usize) < word.skeleton.len())
            .then_some((anchor.index, anchor.index + 1)),
        Level::Mora => word
            .prosody
            .moras
            .get(anchor.index as usize)
            .map(|span| (span.lo, span.hi)),
        Level::Syllable => word
            .prosody
            .syllables
            .get(anchor.index as usize)
            .map(|span| (span.lo, span.hi)),
        Level::Foot => word
            .prosody
            .feet
            .get(anchor.index as usize)
            .copied()
            .and_then(|span| lower_span_to_segments(word, Level::Syllable, span)),
        Level::Pword => word
            .prosody
            .pwords
            .get(anchor.index as usize)
            .copied()
            .and_then(|span| lower_span_to_segments(word, Level::Foot, span)),
        // Core does not own the custom-domain registry needed to follow an
        // arbitrary lower chain. Custom anchors are not rebased in M0 either.
        Level::Custom(_) => None,
    }
}

pub(crate) fn origin_morphs_for_anchor(word: &Word, anchor: AnchorRef) -> smallvec::SmallVec<[usize; 2]> {
    let Some((lo, hi)) = anchor_segment_span(word, anchor) else {
        return smallvec::SmallVec::new();
    };
    word.morph
        .iter()
        .enumerate()
        .filter(|(_, bracket)| bracket.lo <= lo && hi <= bracket.hi)
        .map(|(index, _)| index)
        .collect()
}

/// 回傳前狀態骨架索引 → 後狀態索引的映射(`None` = 該音段被刪);
/// 無刪除時回 `None`,呼叫端視為恆等。
fn apply_seg_deletes(
    after: &mut Word,
    actions: &[Action],
) -> Result<Option<Vec<Option<u32>>>, EngineError> {
    let mut deleted: Vec<usize> = actions
        .iter()
        .filter_map(|a| match *a {
            Action::SegDelete { idx } => Some(idx),
            _ => None,
        })
        .collect();
    if deleted.is_empty() {
        return Ok(None);
    }
    deleted.sort_unstable();
    deleted.dedup();
    let len = after.skeleton.len();
    if let Some(&bad) = deleted.iter().find(|&&i| i >= len) {
        return Err(EngineError::SegIndexOutOfRange { idx: bad, len });
    }
    // Preserve the frozen, pre-deletion anchor geometry.  It is needed below
    // to remember which stable word/stem bracket owned a lost melody anchor.
    let before_delete = after.clone();

    // (a) 骨架移除 + 音段新舊索引映射(None = 已刪)
    let seg_map: Vec<Option<u32>> = {
        let mut map = Vec::with_capacity(len);
        let mut new_idx = 0u32;
        for i in 0..len {
            if deleted.binary_search(&i).is_ok() {
                map.push(None);
            } else {
                map.push(Some(new_idx));
                new_idx += 1;
            }
        }
        map
    };
    let mut kept = 0usize;
    after.skeleton.retain(|_| {
        let keep = seg_map[kept].is_some();
        kept += 1;
        keep
    });

    // Span 平移:lo/hi 各減去其前方被刪的數量
    let shift = |x: u32| -> u32 {
        let cut = deleted.iter().take_while(|&&d| (d as u32) < x).count() as u32;
        x - cut
    };
    // Morphological/prosodic-word brackets live on the segment axis too.  They
    // are structural boundaries (not fake segments), so every segmental
    // deletion must rebase them with the same map as mora/syllable spans.
    // Keep empty brackets: their stable slot preserves domain identity when a
    // complete stem or word is deleted. The executor can therefore keep a
    // Then:/propagate chain on that same (now empty) domain.
    for bracket in after.morph.iter_mut() {
        bracket.lo = shift(bracket.lo);
        bracket.hi = shift(bracket.hi);
    }
    for m in after.prosody.moras.iter_mut() {
        let (lo, hi) = (shift(m.lo), shift(m.hi));
        m.lo = lo;
        m.hi = hi;
    }
    for s in after.prosody.syllables.iter_mut() {
        let (lo, hi) = (shift(s.lo), shift(s.hi));
        s.lo = lo;
        s.hi = hi;
    }
    // 自定域(I14):M0 假設 skeleton 為下層,僅平移;政策細化隨步驟 6+ reparse
    for (_, spans) in after.prosody.extra.iter_mut() {
        for s in spans.iter_mut() {
            let (lo, hi) = (shift(s.lo), shift(s.hi));
            s.lo = lo;
            s.hi = hi;
        }
    }

    // (b)(c) 空節點政策 + 無核心音節清理(先算音節去留,再算莫拉去留)
    // 音節刪除條件:變空,或內部已無任何非空莫拉(無核心)。
    let syl_alive: Vec<bool> = after
        .prosody
        .syllables
        .iter()
        .map(|s| {
            !s.is_empty_node()
                && after
                    .prosody
                    .moras
                    .iter()
                    .any(|m| !m.is_empty_node() && m.within(s))
        })
        .collect();
    // 莫拉刪除條件:空節點且(不落於任何存活音節內)——落於存活音節內的空莫拉
    // 依 keep-empty 存活(8.4);隨死亡音節或孤兒化者刪(8.3)。
    let mora_alive: Vec<bool> = after
        .prosody
        .moras
        .iter()
        .enumerate()
        .map(|(mora_index, m)| {
            if !m.is_empty_node() {
                return true;
            }
            let Some(original_mora) = before_delete.prosody.moras.get(mora_index) else {
                return false;
            };
            before_delete
                .prosody
                .syllables
                .iter()
                .zip(&syl_alive)
                .any(|(s, &alive)| alive && original_mora.within(s))
        })
        .collect();

    // 各層新舊索引映射 + 過濾
    let make_map = |alive: &[bool]| -> Vec<Option<u32>> {
        let mut n = 0u32;
        alive
            .iter()
            .map(|&a| {
                if a {
                    let v = Some(n);
                    n += 1;
                    v
                } else {
                    None
                }
            })
            .collect()
    };
    let mora_map = make_map(&mora_alive);
    let syl_map = make_map(&syl_alive);
    let mut i = 0;
    after.prosody.moras.retain(|_| {
        let k = mora_alive[i];
        i += 1;
        k
    });
    let mut i = 0;
    after.prosody.syllables.retain(|_| {
        let k = syl_alive[i];
        i += 1;
        k
    });

    // 音步(over 音節)/韻詞(over 音步):依音節映射平移;變空即刪(on-daughter-loss delete)。
    remap_upper_layer(&mut after.prosody.feet, &syl_map);
    let feet_alive: Vec<bool> = after
        .prosody
        .feet
        .iter()
        .map(|f| !f.is_empty_node())
        .collect();
    let feet_map = make_map(&feet_alive);
    after.prosody.feet.retain(|f| !f.is_empty_node());
    remap_upper_layer(&mut after.prosody.pwords, &feet_map);
    after.prosody.pwords.retain(|p| !p.is_empty_node());

    // (d) 旋律 links 重映射;錨點消失 → 邊移除(on-anchor-loss float,D14)
    for tier in after.melodies.iter_mut() {
        let map: &dyn Fn(u32) -> Option<u32> = match tier.anchor {
            Level::Segment => &|i| seg_map.get(i as usize).copied().flatten(),
            Level::Mora => &|i| mora_map.get(i as usize).copied().flatten(),
            Level::Syllable => &|i| syl_map.get(i as usize).copied().flatten(),
            Level::Foot => &|i| feet_map.get(i as usize).copied().flatten(),
            Level::Pword => &|i| Some(i), // pword 極少作 anchor;M0 不映射
            Level::Custom(_) => &|i| Some(i), // 自定域(I14):M0 僅平移標 stale,錨點索引不映射
        };
        // 錨點軸座標平移量:舊索引 → 其下方存活數(= 新座標)
        let coord = |old: u32| -> u32 { (0..old).filter(|&i| map(i).is_some()).count() as u32 };
        for a in tier.seq.iter_mut() {
            let mut new_links = crate::repr::melody::Links::new();
            let mut dropped_at: Option<u32> = None;
            let mut dropped_morphs = None;
            for l in a.links.iter() {
                if let Some(ni) = map(l.index) {
                    new_links.push(AnchorRef::new(l.level, ni));
                } else {
                    if dropped_at.is_none() {
                        dropped_at = Some(coord(l.index));
                        dropped_morphs = Some(origin_morphs_for_anchor(&before_delete, *l));
                    }
                }
            }
            if new_links.is_empty() && !a.links.is_empty() {
                // 浮游化(D14):寫入原位記憶(I11 v2,重編後座標)
                a.origin = dropped_at;
                a.origin_morphs = dropped_morphs.unwrap_or_default();
            } else if let Some(o) = a.origin {
                a.origin = Some(coord(o)); // 既有原位同步重映射
            }
            a.links = new_links; // 全消失 = 回浮游,序列原位不動(D6)
        }
    }

    // (e) stale 標記(D23):骨架已變動,韻律結構視為過期(重剖機制留步驟 6+)
    after.stale.mark(Level::Mora);
    after.stale.mark(Level::Syllable);
    if !after.prosody.feet.is_empty() {
        after.stale.mark(Level::Foot);
    }
    Ok(Some(seg_map))
}

/// SegInsert 連鎖(I13 的對稱面):骨架插入 → 型態括號吸收 → 韻律 Span 平移
/// → 旋律 links 重映射 → stale 標記。
///
/// 歸屬政策(新音段落在哪些域裡):
/// - **型態括號**(詞/詞幹/詞根)必須吸收,否則插入的音段會落在所有詞之外,
///   後續 `#`/`##` 斷言與 stage 疆界都會錯。落在括號內部者自然被吸收;
///   落在接縫處者由 [`InsertAffinity`] 決定歸左還是歸右——接縫恰有一個括號吸收,
///   括號因此保持相鄰不重疊。同座標多筆插入以 Left 先於 Right 排列。
/// - **韻律節點**(莫拉/音節/…)只吸收**內部**插入(Span 連續性使然);
///   落在邊界的插入成為節外殘渣,交由 stale + lazy reparse 處理,與 SegDelete
///   留下無核心殘渣的作法一致。
fn apply_seg_inserts(
    after: &mut Word,
    actions: &[Action],
    seg_map: Option<&[Option<u32>]>,
) -> Result<(), EngineError> {
    // 前狀態長度:同批 SegDelete 已跑過,故取映射長度;無刪除時骨架長度未變。
    let before_len = seg_map.map_or(after.skeleton.len(), <[_]>::len);
    let mut inserts: Vec<(usize, InsertAffinity, Seg)> = Vec::new();
    for action in actions {
        let Action::SegInsert {
            at,
            sym,
            feats,
            affinity,
        } = *action
        else {
            continue;
        };
        if at > before_len {
            return Err(EngineError::SegIndexOutOfRange {
                idx: at,
                len: before_len,
            });
        }
        // 插入點以前狀態座標凍結(I1);同批刪除已重編,故換算成「左方存活數」。
        let at = match seg_map {
            None => at,
            Some(map) => map[..at].iter().filter(|slot| slot.is_some()).count(),
        };
        inserts.push((at, affinity, Seg::new(sym, feats)));
    }
    if inserts.is_empty() {
        return Ok(());
    }
    // 同座標:歸左者排在歸右者之前,括號才切得開(Action 序在同 affinity 內保留)。
    inserts.sort_by_key(|&(at, affinity, _)| (at, affinity == InsertAffinity::Right));

    let at_point = |x: u32| inserts.iter().filter(|&&(p, _, _)| p as u32 == x).count() as u32;
    let right_at = |x: u32| {
        inserts
            .iter()
            .filter(|&&(p, affinity, _)| p as u32 == x && affinity == InsertAffinity::Right)
            .count() as u32
    };
    // 不晚於座標 x 的插入數:原音段 i 的新索引 = i + upto(i)。
    let upto = |x: u32| inserts.iter().filter(|&&(p, _, _)| (p as u32) <= x).count() as u32;
    let before = |x: u32| upto(x) - at_point(x);

    // (a) 骨架插入。
    let old = std::mem::take(&mut after.skeleton);
    let old_len = old.len();
    let mut skeleton = Vec::with_capacity(old_len + inserts.len());
    for (index, seg) in old.into_iter().enumerate() {
        skeleton.extend(
            inserts
                .iter()
                .filter(|(at, _, _)| *at == index)
                .map(|(_, _, seg)| *seg),
        );
        skeleton.push(seg);
    }
    skeleton.extend(
        inserts
            .iter()
            .filter(|(at, _, _)| *at == old_len)
            .map(|(_, _, seg)| *seg),
    );
    after.skeleton = skeleton;

    // (b) 型態括號:內部插入自然吸收,接縫處依 affinity 分邊(見上方政策)。
    let rebased: Vec<(u32, u32)> = after
        .morph
        .iter()
        .map(|bracket| {
            if bracket.lo == bracket.hi {
                // 空括號無成員可保:整個停在該座標所有插入之後,維持與鄰居相接。
                let at = bracket.lo + upto(bracket.lo);
                return (at, at);
            }
            // 起點吸收該座標的「歸右」插入;終點吸收該座標的「歸左」插入
            // (歸左者已排在歸右者之前,故 upto(hi) - right_at(hi) 即到此為止)。
            let lo = bracket.lo + upto(bracket.lo) - right_at(bracket.lo);
            let hi = bracket.hi + upto(bracket.hi) - right_at(bracket.hi);
            (lo, hi)
        })
        .collect();
    for (bracket, (lo, hi)) in after.morph.iter_mut().zip(rebased) {
        bracket.lo = lo;
        bracket.hi = hi;
    }

    // (c) 韻律 Span:保留原成員,只有內部插入被吸收。
    let rebase = |span: &mut Span| {
        if span.lo == span.hi {
            // 空節點無成員可保:停在插入音段之前。
            let at = span.lo + before(span.lo);
            span.lo = at;
            span.hi = at;
        } else {
            span.lo += upto(span.lo);
            // 終點只跟到最後一個原成員之後:邊界上的插入不被吸收。
            span.hi += upto(span.hi - 1);
        }
    };
    for span in after.prosody.moras.iter_mut() {
        rebase(span);
    }
    for span in after.prosody.syllables.iter_mut() {
        rebase(span);
    }
    // 自定域(I14):M0 假設 skeleton 為下層,與莫拉/音節同處理。
    for (_, spans) in after.prosody.extra.iter_mut() {
        for span in spans.iter_mut() {
            rebase(span);
        }
    }
    // 音步/韻詞索引音節/音步,節點數不變 → 不需重編。

    // (d) 旋律 links:只有錨在 segment 層的 tier 需平移;其餘層節點數不變。
    for tier in after.melodies.iter_mut() {
        if tier.anchor != Level::Segment {
            continue;
        }
        for autoseg in tier.seq.iter_mut() {
            for link in autoseg.links.iter_mut() {
                *link = AnchorRef::new(link.level, link.index + upto(link.index));
            }
            if let Some(origin) = autoseg.origin {
                autoseg.origin = Some(origin + upto(origin));
            }
        }
    }

    // (e) stale 標記(D23):骨架已變動,韻律結構視為過期。
    after.stale.mark(Level::Mora);
    after.stale.mark(Level::Syllable);
    if !after.prosody.feet.is_empty() {
        after.stale.mark(Level::Foot);
    }
    Ok(())
}

/// 上層(音步/韻詞)Span 依下層新舊映射重編:端點取存活下層節點的新索引範圍。
pub(crate) fn remap_upper_layer(spans: &mut [crate::repr::prosody::Span], lower_map: &[Option<u32>]) {
    for s in spans.iter_mut() {
        // [lo,hi) 內存活者的新索引 min/max
        let mut new_lo = None;
        let mut new_hi = None;
        for old in s.lo..s.hi {
            if let Some(&Some(ni)) = lower_map.get(old as usize) {
                new_lo = Some(new_lo.map_or(ni, |v: u32| v.min(ni)));
                new_hi = Some(new_hi.map_or(ni + 1, |v: u32| v.max(ni + 1)));
            }
        }
        match (new_lo, new_hi) {
            (Some(lo), Some(hi)) => {
                s.lo = lo;
                s.hi = hi;
            }
            _ => {
                // 全滅:壓成空節點,呼叫端隨後過濾
                let base = lower_map.get(s.lo as usize).and_then(|&m| m).unwrap_or(0);
                s.lo = base;
                s.hi = base;
            }
        }
    }
}

/// 套用所有音段規則通道(SegRewrite):整段替換,骨架長度與所有索引不變(I12)。
/// 同批多個 SegRewrite 指向同一音段時依 Action 序後者為準(parallel 同拍衝突的確定性解)。
fn apply_segmental(after: &mut Word, actions: &[Action]) -> Result<(), EngineError> {
    for a in actions {
        if let Action::SegRewrite { idx, sym, feats } = *a {
            let len = after.skeleton.len();
            let seg = after
                .skeleton
                .get_mut(idx)
                .ok_or(EngineError::SegIndexOutOfRange { idx, len })?;
            *seg = Seg::new(sym, feats);
        }
    }
    Ok(())
}

/// 套用所有韻律原語(dominate/release):就地擴縮 Span,節點數不變。
fn apply_prosodic(after: &mut Word, actions: &[Action]) -> Result<(), EngineError> {
    for a in actions {
        match *a {
            Action::Dominate {
                level,
                node,
                target,
            } => {
                let spans = after
                    .prosody
                    .level_mut(level)
                    .ok_or(EngineError::NotAProsodyLevel(level))?;
                let len = spans.len();
                let s =
                    spans
                        .get_mut(node)
                        .ok_or(EngineError::NodeOutOfRange { level, node, len })?;
                // 最小連續擴展以涵蓋 target(補償性延長:空莫拉向元音重掛)。
                s.lo = s.lo.min(target);
                s.hi = s.hi.max(target + 1);
            }
            Action::Release {
                level,
                node,
                target,
            } => {
                let spans = after
                    .prosody
                    .level_mut(level)
                    .ok_or(EngineError::NotAProsodyLevel(level))?;
                let len = spans.len();
                let s =
                    spans
                        .get_mut(node)
                        .ok_or(EngineError::NodeOutOfRange { level, node, len })?;
                if !s.contains_idx(target) {
                    // 已不支配 target:冪等 noop。
                } else if target == s.lo {
                    s.lo += 1; // 縮左端(可縮成空節點,合法暫態)
                } else if target + 1 == s.hi {
                    s.hi -= 1; // 縮右端
                } else {
                    return Err(EngineError::ReleaseWouldSplit {
                        level,
                        node,
                        target,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// 套用所有旋律原語,逐 tier 重建序列。
fn apply_melodic(after: &mut Word, actions: &[Action]) -> Result<(), EngineError> {
    // 涉及的 tier,保序去重(讓重建對每個 tier 恰跑一次)。
    let mut tiers: Vec<_> = Vec::new();
    for a in actions {
        if let Some(t) = a.tier() {
            if !tiers.contains(&t) {
                tiers.push(t);
            }
        }
    }
    for tier in tiers {
        apply_tier(after, tier, actions)?;
    }
    Ok(())
}

fn apply_tier(
    after: &mut Word,
    tier: crate::repr::intern::SymId,
    actions: &[Action],
) -> Result<(), EngineError> {
    let ti = after
        .melodies
        .iter()
        .position(|m| m.name == tier)
        .ok_or(EngineError::TierNotFound(tier))?;
    let seq_len = after.melodies[ti].seq.len();

    // ── 階段 A:就地改邊(associate/delink),索引指前狀態,不改長度 ──
    for a in actions {
        match *a {
            Action::Associate {
                tier: t,
                seq_idx,
                anchor,
            } if t == tier => {
                if seq_idx >= seq_len {
                    return Err(EngineError::SeqIndexOutOfRange {
                        tier,
                        idx: seq_idx,
                        len: seq_len,
                    });
                }
                add_link(&mut after.melodies[ti].seq[seq_idx].links, anchor);
            }
            Action::Delink {
                tier: t,
                seq_idx,
                anchor,
            } if t == tier => {
                if seq_idx >= seq_len {
                    return Err(EngineError::SeqIndexOutOfRange {
                        tier,
                        idx: seq_idx,
                        len: seq_len,
                    });
                }
                after.melodies[ti].seq[seq_idx]
                    .links
                    .retain(|x| *x != anchor);
            }
            _ => {}
        }
    }

    // ── 階段 B:收集 delete/insert(仍以前狀態索引)──
    let mut deleted = vec![false; seq_len];
    // ins_before[i] = 要插在前狀態第 i 項之前的新自體段;i==seq_len 表示尾端。
    let mut ins_before: Vec<Vec<Autoseg>> = (0..=seq_len).map(|_| Vec::new()).collect();
    for a in actions {
        match a {
            Action::Delete { tier: t, seq_idx } if *t == tier => {
                if *seq_idx >= seq_len {
                    return Err(EngineError::SeqIndexOutOfRange {
                        tier,
                        idx: *seq_idx,
                        len: seq_len,
                    });
                }
                deleted[*seq_idx] = true;
            }
            Action::Insert {
                tier: t,
                at,
                val,
                links,
                origin,
            } if *t == tier => {
                let pos = at.unwrap_or(seq_len);
                if pos > seq_len {
                    return Err(EngineError::InsertPosOutOfRange {
                        tier,
                        at: pos,
                        len: seq_len,
                    });
                }
                let mut links: Links = links.clone();
                normalize_links(&mut links);
                let origin_morphs = origin
                    .map(|index| {
                        origin_morphs_for_anchor(
                            after,
                            AnchorRef::new(after.melodies[ti].anchor, index),
                        )
                    })
                    .unwrap_or_default();
                ins_before[pos].push(Autoseg {
                    val: *val,
                    links,
                    origin: *origin,
                    origin_morphs,
                });
            }
            _ => {}
        }
    }

    // ── 階段 C:一次重建 seq(過濾 deleted、插入 inserts)──
    let old = std::mem::take(&mut after.melodies[ti].seq);
    let mut new_seq: Vec<Autoseg> = Vec::with_capacity(old.len());
    for (i, seg) in old.into_iter().enumerate() {
        new_seq.append(&mut ins_before[i]);
        if !deleted[i] {
            new_seq.push(seg);
        }
    }
    new_seq.append(&mut ins_before[seq_len]); // at == len 的追加
    after.melodies[ti].seq = new_seq;
    Ok(())
}

/// 加一條邊:冪等(已存在則 noop),維持依 index 遞增(melody 註解的排序不變量)。
fn add_link(links: &mut Links, anchor: AnchorRef) {
    if !links.contains(&anchor) {
        links.push(anchor);
        links.sort_by(|a, b| a.index.cmp(&b.index));
    }
}

/// 新自體段的 links 正規化:排序 + 去重(與 `add_link` 同不變量)。
fn normalize_links(links: &mut Links) {
    links.sort_by(|a, b| a.index.cmp(&b.index));
    links.dedup();
}
