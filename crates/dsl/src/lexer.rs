//! logos lexer(I6):入口先 NFC 正規化(ã 一碼 vs 兩碼的變音符坑,統一於此)。
//!
//! 詞法極簡:識別字(含連字號,涵蓋 `dock-tone`/`adjacent-equal`/`prefer-left`)+
//! 標點。關鍵字不設專用 token——在 parser 依字串判定,避免與規則名/IPA 符號撞名
//! (strategy 名是開放集 D28,本就須以識別字承載)。
//!
//! 註解:`/* … */` 區塊註解(專案擁有者 2026-07-12 定案;`#` 已被詞界佔用 D19,
//! `//` 已被 Lexurgy 沿用欄佔用)。可跨行;跨行時吞掉其中的換行,兩側殘句併為一行。
//! 詞界 `#` 為獨立 token。

use logos::Logos;
use unicode_normalization::UnicodeNormalization;

#[derive(Logos, Debug, Clone, PartialEq, Eq, Hash)]
#[logos(skip r"[ \t\r]+")]
pub enum Tok {
    #[token("\n")]
    Newline,

    #[regex(r"/\*[^*]*\*+([^/*][^*]*\*+)*/", logos::skip)]
    Comment,

    #[token(":")]
    Colon,
    #[token("&")]
    Amp,
    #[token("~")]
    Tilde,
    #[token("=>")]
    #[token("→")]
    Arrow,
    /// `->`(dominate 的目標箭頭;與改寫箭頭 `=>` 區分)
    #[token("->")]
    ThinArrow,
    #[token("@")]
    At,
    #[token(".")]
    Dot,
    #[token("<")]
    Lt,
    #[token(">")]
    Gt,
    #[token("//")]
    DoubleSlash,
    #[token("/")]
    Slash,
    #[token("_")]
    Underscore,
    #[token("{")]
    LBrace,
    #[token("}")]
    RBrace,
    #[token("[")]
    LBrack,
    #[token("]")]
    RBrack,
    #[token("(")]
    LParen,
    #[token(")")]
    RParen,
    #[token(",")]
    Comma,
    #[token("+")]
    Plus,
    #[token("-")]
    Minus,
    #[token("##")]
    DoubleHash,
    #[token("#")]
    Hash,
    #[token("?")]
    Question,
    #[token("||")]
    DoublePipe,
    #[token("|")]
    Pipe,
    #[token("*")]
    Star,
    /// 只由 [`lex_lines`] 依原始 token span 合成；區分 `[cons]*` 與 `[cons] *`。
    #[token("\0?")]
    RepeatQuestion,
    #[token("\0+")]
    RepeatPlus,
    #[token("\0*")]
    RepeatStar,
    #[token("!")]
    Bang,
    /// `%`:capture 引用(`%1`)。緊貼在 term 之後時合成為 [`Tok::CaptureMark`]。
    #[token("%")]
    Percent,
    /// 只由 [`lex_lines`] 合成:緊貼 term 的 `%`,區分定義 `[cons]%1` 與引用 `[cons] %1`。
    #[token("\0%")]
    CaptureMark,
    /// 只由 [`lex_lines`] 合成:緊貼引用編號的 `<`,即 `%1<tone>` 的 tier 清單。
    #[token("\0<")]
    TierOpen,

    /// 識別字:字母開頭,可含字母/變音/數字/連字號(IPA 友善)。
    /// `Ø` 亦落入此類,由 parser 判為零特徵記號。
    #[regex(r"\\[A-Za-z]\\[\p{L}][\p{L}\p{M}\p{N}\-]*", |lex| lex.slice().to_owned())]
    #[regex(r"[\p{L}][\p{L}\p{M}\p{N}\-]*", |lex| lex.slice().to_owned())]
    Ident(String),

    /// 整數(shift 的步數)。
    #[regex(r"[0-9]+", |lex| lex.slice().parse::<u32>().ok())]
    Int(u32),
}

/// 詞法錯誤:位置 + 該行內容片段。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("lex error at byte {at}: unexpected character {snippet:?}")]
pub struct LexError {
    pub at: usize,
    pub snippet: String,
}

/// 整檔 token 化(先 NFC),回傳**依行分組**的 token 序列(空行濾除)。
/// 行導向讓 parser 逐行小步解析,錯誤定位天然以行為界。
pub fn lex_lines(src: &str) -> Result<Vec<Vec<Tok>>, LexError> {
    let src: String = src.nfc().collect();
    let mut lines: Vec<Vec<Tok>> = Vec::new();
    let mut cur: Vec<Tok> = Vec::new();
    let mut lexer = Tok::lexer(&src);
    let mut previous_end = 0usize;
    while let Some(t) = lexer.next() {
        let span = lexer.span();
        match t {
            Ok(Tok::Newline) => {
                if !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                }
            }
            Ok(
                Tok::RepeatQuestion
                | Tok::RepeatPlus
                | Tok::RepeatStar
                | Tok::CaptureMark
                | Tok::TierOpen,
            ) => {
                // NUL-prefixed spellings are reserved for the synthetic variants above.
                return Err(LexError {
                    at: span.start,
                    snippet: lexer.slice().to_owned(),
                });
            }
            Ok(tok) => {
                let follows_term = cur.last().is_some_and(|previous| {
                    matches!(
                        previous,
                        Tok::Ident(_)
                            | Tok::RBrack
                            | Tok::RBrace
                            | Tok::RParen
                            | Tok::DoubleHash
                            | Tok::Hash
                            | Tok::Dot
                    )
                });
                let adjacent = span.start == previous_end;
                // A capture may also close on a repeated term (`[cons]+%1`); the
                // parser then asks for parentheses rather than misreading it.
                let follows_repeat = cur.last().is_some_and(|previous| {
                    matches!(
                        previous,
                        Tok::RepeatQuestion | Tok::RepeatPlus | Tok::RepeatStar
                    )
                });
                let follows_reference_number = cur.len() >= 2
                    && matches!(cur[cur.len() - 1], Tok::Int(_))
                    && cur[cur.len() - 2] == Tok::Percent;
                // A capture reference is a term too, so `%1+` reads as a repeater
                // (which the lowering then rejects) rather than a stem boundary.
                let repeatable = follows_term || follows_reference_number;
                let tok = match tok {
                    Tok::Question if repeatable && adjacent => Tok::RepeatQuestion,
                    Tok::Plus if repeatable && adjacent => Tok::RepeatPlus,
                    Tok::Star if repeatable && adjacent => Tok::RepeatStar,
                    Tok::Percent if (follows_term || follows_repeat) && adjacent => {
                        Tok::CaptureMark
                    }
                    Tok::Lt if follows_reference_number && adjacent => Tok::TierOpen,
                    other => other,
                };
                cur.push(tok);
            }
            Err(()) => {
                return Err(LexError {
                    at: span.start,
                    snippet: lexer.slice().to_owned(),
                })
            }
        }
        previous_end = span.end;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_rule_line_with_hyphen_names_and_matrix() {
        let lines = lex_lines("dock-tone: dock tone&floating strategy nearest\n").unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0][0], Tok::Ident("dock-tone".into()));
        assert_eq!(lines[0][1], Tok::Colon);
        let lines = lex_lines("[+voice]&onset => [-voice] /* devoice */\n").unwrap();
        assert_eq!(
            lines[0],
            vec![
                Tok::LBrack,
                Tok::Plus,
                Tok::Ident("voice".into()),
                Tok::RBrack,
                Tok::Amp,
                Tok::Ident("onset".into()),
                Tok::Arrow,
                Tok::LBrack,
                Tok::Minus,
                Tok::Ident("voice".into()),
                Tok::RBrack,
            ]
        );
    }

    #[test]
    fn block_comments_including_tricky_closers() {
        // `**/` 收尾與跨行皆可
        let lines = lex_lines("a /* x **/ b\n/* multi\nline */ c\n").unwrap();
        assert_eq!(
            lines,
            vec![
                vec![Tok::Ident("a".into()), Tok::Ident("b".into())],
                vec![Tok::Ident("c".into())],
            ]
        );
    }

    #[test]
    fn nfc_normalizes_at_entry() {
        // "ã" 兩碼(a + U+0303)與一碼應 lex 出同一識別字
        let two = lex_lines("a\u{0303}\n").unwrap();
        let one = lex_lines("\u{00e3}\n").unwrap();
        assert_eq!(two, one);
    }

    #[test]
    fn distinguishes_attached_repeaters_from_spaced_deletion() {
        let lines = lex_lines("r:\n  [cons]* a+ b? => [vcd] *\n").unwrap();
        assert!(lines[1].contains(&Tok::RepeatStar));
        assert!(lines[1].contains(&Tok::RepeatPlus));
        assert!(lines[1].contains(&Tok::RepeatQuestion));
        assert_eq!(lines[1].last(), Some(&Tok::Star));
    }
}
