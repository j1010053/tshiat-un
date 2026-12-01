//! A conservative, source-oriented Lexurgy (`.lsc`) to qy (`.qy`) converter.
//!
//! This module deliberately does not try to be a second sound-change parser.  It
//! performs the small number of spelling changes where the two syntaxes differ,
//! and preserves everything else for the qy parser.  Constructs which qy cannot
//! yet represent are either commented out with a diagnostic or rejected,
//! according to [`ConversionOptions`].

use std::fmt;

/// How the converter should handle a construct that qy intentionally defers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferredHandling {
    /// Preserve the source as qy block comments and emit a warning.
    Defer,
    /// Return a conversion error pointing at the unsupported statement.
    Reject,
}

/// Per-feature policy for the parts of Lexurgy that are not converted yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversionOptions {
    pub romanization: DeferredHandling,
    pub syllables: DeferredHandling,
    pub diacritics: DeferredHandling,
    pub stress: DeferredHandling,
    /// Captures, multiword rules, groups, and other syntax which cannot yet be
    /// represented faithfully in qy.
    pub unsupported: DeferredHandling,
}

impl ConversionOptions {
    /// Reject every construct that the converter does not implement yet.
    pub const fn strict() -> Self {
        Self {
            romanization: DeferredHandling::Reject,
            syllables: DeferredHandling::Reject,
            diacritics: DeferredHandling::Reject,
            stress: DeferredHandling::Reject,
            unsupported: DeferredHandling::Reject,
        }
    }

    fn handling(self, kind: DeferredKind) -> DeferredHandling {
        match kind {
            DeferredKind::Romanization => self.romanization,
            DeferredKind::Syllables => self.syllables,
            DeferredKind::Diacritic => self.diacritics,
            DeferredKind::Stress => self.stress,
            DeferredKind::UnsupportedSyntax => self.unsupported,
        }
    }
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            romanization: DeferredHandling::Defer,
            syllables: DeferredHandling::Defer,
            diacritics: DeferredHandling::Defer,
            stress: DeferredHandling::Defer,
            unsupported: DeferredHandling::Defer,
        }
    }
}

/// A Lexurgy construct whose semantics are intentionally postponed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeferredKind {
    Romanization,
    Syllables,
    Diacritic,
    Stress,
    UnsupportedSyntax,
}

impl DeferredKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Romanization => "romanization",
            Self::Syllables => "syllables",
            Self::Diacritic => "diacritic",
            Self::Stress => "stress",
            Self::UnsupportedSyntax => "unsupported syntax",
        }
    }
}

/// One-based source location plus the original UTF-8 byte offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourcePosition {
    pub offset: usize,
    pub line: usize,
    pub column: usize,
}

/// Half-open source span (`start <= offset < end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    pub start: SourcePosition,
    pub end: SourcePosition,
}

/// Severity of a conversion diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticSeverity {
    Warning,
    Error,
}

/// A diagnostic tied to the original `.lsc` source, not the generated output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionDiagnostic {
    pub severity: DiagnosticSeverity,
    pub kind: DeferredKind,
    pub message: String,
    pub span: SourceSpan,
}

/// Successfully converted qy source and any explicit deferral warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    pub output: String,
    pub diagnostics: Vec<ConversionDiagnostic>,
}

impl Conversion {
    pub fn warnings(&self) -> impl Iterator<Item = &ConversionDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Warning)
    }
}

/// One or more deferred constructs were rejected by the selected options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionError {
    pub diagnostics: Vec<ConversionDiagnostic>,
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.diagnostics.as_slice() {
            [] => f.write_str("Lexurgy conversion failed"),
            [diagnostic] => write!(
                f,
                "{} at {}:{}",
                diagnostic.message, diagnostic.span.start.line, diagnostic.span.start.column
            ),
            diagnostics => write!(
                f,
                "Lexurgy conversion failed with {} unsupported statements",
                diagnostics.len()
            ),
        }
    }
}

impl std::error::Error for ConversionError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Blank,
    Declaration(Option<DeferredKind>),
    BlockHeader(Option<DeferredKind>),
    Other,
}

#[derive(Debug, Clone, Copy)]
struct SourceLine {
    start: usize,
    end: usize,
    code_start: usize,
    code_end: usize,
    kind: LineKind,
}

impl SourceLine {
    fn code<'a>(self, source: &'a str) -> &'a str {
        &source[self.code_start..self.code_end]
    }
}

/// Convert Lexurgy source to qy source without interpreting sound-change rules.
///
/// The conversion is lexical and context-aware:
///
/// - a Lexurgy word boundary `$` becomes qy's `#`;
/// - a feature variable such as `$Place` inside a matrix becomes `αPlace`;
/// - a Lexurgy `#` line comment becomes a qy block comment;
/// - simple segmental diacritics are expanded into generated qy symbols;
/// - romanizers, syllabification, advanced diacritics, stress, and unsupported
///   syntax follow their policy in [`ConversionOptions`].
///
/// Lexurgy's `$$` becomes qy's `##` when used as an environment assertion, and
/// the containing rule is emitted with `stage: phrase` so the assertion can see
/// the adjacent word.
/// Structural replacement/joining with `$$` and `$1`/`$.1` captures are still
/// deferred or rejected rather than approximated.
pub fn convert_lsc(
    source: &str,
    options: ConversionOptions,
) -> Result<Conversion, ConversionError> {
    let lines = source_lines(source);
    let chunks = statement_chunks(source, &lines);
    let symbols = simple_symbol_declarations(source, &lines);
    let feature_atoms = declared_feature_atoms(source, &lines);
    let explicit_symbol_names: Vec<String> =
        symbols.iter().map(|symbol| symbol.name.clone()).collect();
    let mut generated_symbol_names = explicit_symbol_names.clone();
    let mut generated_declarations = Vec::new();
    let mut generated_declarations_emitted = false;
    // Marks of `Diacritic` declarations that were deferred rather than expanded.
    let mut deferred_marks: Vec<(String, DeferredKind)> = Vec::new();
    let mut output = String::with_capacity(source.len());
    let mut diagnostics = Vec::new();
    let mut rejected = Vec::new();
    let mut cursor = 0;
    let mut matrix_depth = 0usize;

    for chunk in chunks {
        let start = lines[chunk.start].start;
        let end = lines[chunk.end - 1].end;
        if cursor < start {
            transform_fragment(&source[cursor..start], &mut output, &mut matrix_depth);
        }
        if !generated_declarations_emitted
            && matches!(lines[chunk.start].kind, LineKind::BlockHeader(_))
            && !generated_declarations.is_empty()
        {
            emit_generated_declarations(&mut output, &generated_declarations);
            generated_declarations_emitted = true;
        }

        let statement_lines = &lines[chunk.start..chunk.end];
        let mut explicit_kind = chunk.explicit_kind;
        if explicit_kind == Some(DeferredKind::Diacritic) {
            if let Some(diacritic) = parse_simple_diacritic(source, statement_lines) {
                if diacritic.is_stress() {
                    explicit_kind = Some(DeferredKind::Stress);
                } else if !symbols.is_empty()
                    && diacritic
                        .atoms
                        .iter()
                        .all(|atom| feature_atoms.contains(atom))
                    && diacritic.can_form_qy_symbol()
                {
                    comment_out_expanded(&source[start..end], &mut output);
                    for symbol in &symbols {
                        let name = if diacritic.before {
                            format!("{}{}", diacritic.mark, symbol.name)
                        } else {
                            format!("{}{}", symbol.name, diacritic.mark)
                        };
                        if generated_symbol_names.contains(&name) {
                            continue;
                        }
                        generated_symbol_names.push(name.clone());
                        let mut atoms = symbol.atoms.clone();
                        atoms.extend(diacritic.atoms.iter().cloned());
                        generated_declarations.push(format!("Symbol {name} [{}]", atoms.join(" ")));
                    }
                    matrix_depth = 0;
                    cursor = end;
                    continue;
                }
            }
        }
        // Reaching here with a diacritic kind means the declaration was not
        // expanded, so later statements spelling its mark cannot be converted
        // faithfully either.
        if matches!(
            explicit_kind,
            Some(DeferredKind::Diacritic | DeferredKind::Stress)
        ) {
            if let Some(mark) = diacritic_mark(source, statement_lines) {
                let kind = explicit_kind.expect("checked above");
                if !deferred_marks.iter().any(|(known, _)| *known == mark) {
                    deferred_marks.push((mark, kind));
                }
            }
        }

        let kind = explicit_kind
            .or_else(|| statement_uses_deferred_diacritic(source, statement_lines, &deferred_marks))
            .or_else(|| {
                statement_has_unsupported_syntax(source, statement_lines)
                    .then_some(DeferredKind::UnsupportedSyntax)
            });

        if let Some(kind) = kind {
            let span = statement_span(source, &lines[chunk.start..chunk.end]);
            let handling = options.handling(kind);
            let severity = match handling {
                DeferredHandling::Defer => DiagnosticSeverity::Warning,
                DeferredHandling::Reject => DiagnosticSeverity::Error,
            };
            let diagnostic = ConversionDiagnostic {
                severity,
                kind,
                message: match handling {
                    DeferredHandling::Defer => format!(
                        "deferred Lexurgy {}; source was preserved as qy comments",
                        kind.as_str()
                    ),
                    DeferredHandling::Reject => {
                        format!("Lexurgy {} is not enabled for qy conversion", kind.as_str())
                    }
                },
                span,
            };

            match handling {
                DeferredHandling::Defer => {
                    comment_out_deferred(&source[start..end], kind, span.start, &mut output);
                    diagnostics.push(diagnostic);
                }
                DeferredHandling::Reject => {
                    // Keep scanning so callers get all source diagnostics in one pass.
                    rejected.push(diagnostic);
                }
            }
            // A deferred statement is a complete top-level unit.  Brackets in its
            // preserved source must not leak lexical state into the next statement.
            matrix_depth = 0;
        } else if matches!(lines[chunk.start].kind, LineKind::BlockHeader(_))
            && statement_uses_between_word_environment(source, statement_lines)
        {
            transform_phrase_rule_block(source, statement_lines, &mut output, &mut matrix_depth);
        } else {
            transform_fragment(&source[start..end], &mut output, &mut matrix_depth);
        }
        cursor = end;
    }

    if cursor < source.len() {
        transform_fragment(&source[cursor..], &mut output, &mut matrix_depth);
    }

    if !generated_declarations_emitted && !generated_declarations.is_empty() {
        emit_generated_declarations(&mut output, &generated_declarations);
    }

    if rejected.is_empty() {
        Ok(Conversion {
            output,
            diagnostics,
        })
    } else {
        Err(ConversionError {
            diagnostics: rejected,
        })
    }
}

fn emit_generated_declarations(output: &mut String, declarations: &[String]) {
    if !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str("/* generated from supported Lexurgy diacritics */\n");
    for declaration in declarations {
        output.push_str(declaration);
        output.push('\n');
    }
}

#[derive(Debug, Clone)]
struct SimpleSymbolDeclaration {
    name: String,
    atoms: Vec<String>,
}

#[derive(Debug, Clone)]
struct SimpleDiacritic {
    mark: String,
    before: bool,
    atoms: Vec<String>,
}

impl SimpleDiacritic {
    fn is_stress(&self) -> bool {
        self.mark.contains(['ˈ', 'ˌ'])
            || self.atoms.iter().any(|atom| {
                matches!(
                    atom.as_str(),
                    "str" | "unstr" | "stress" | "stressed" | "unstressed"
                )
            })
    }

    fn can_form_qy_symbol(&self) -> bool {
        if self.mark.is_empty()
            || self.mark.chars().any(char::is_whitespace)
            || self.mark.contains([
                '+', '-', '*', '?', '[', ']', '{', '}', '(', ')', '/', ':', '#', '\\', '$', '!',
                '@', '&',
            ])
        {
            return false;
        }
        !self.before || self.mark.chars().next().is_some_and(char::is_alphabetic)
    }
}

fn simple_symbol_declarations(source: &str, lines: &[SourceLine]) -> Vec<SimpleSymbolDeclaration> {
    let mut declarations = Vec::new();
    for line in lines {
        let code = line.code(source);
        if !starts_keyword(code, "Symbol") || code.contains(',') || code.contains('\\') {
            continue;
        }
        let rest = code["Symbol".len()..].trim_start();
        let name_end = rest
            .char_indices()
            .find_map(|(offset, ch)| (ch.is_whitespace() || ch == '[').then_some(offset))
            .unwrap_or(rest.len());
        let name = rest[..name_end].trim();
        if name.is_empty() {
            continue;
        }
        let atoms = matrix_atoms(rest).unwrap_or_default();
        declarations.push(SimpleSymbolDeclaration {
            name: name.to_owned(),
            atoms,
        });
    }
    declarations
}

fn declared_feature_atoms(source: &str, lines: &[SourceLine]) -> Vec<String> {
    let mut atoms = Vec::new();
    for line in lines {
        let code = line.code(source);
        if !starts_keyword(code, "Feature") {
            continue;
        }
        let Some(open) = code.find('(') else {
            continue;
        };
        let Some(close) = code.rfind(')') else {
            continue;
        };
        for raw in code[open + 1..close].split(',') {
            let atom = raw.trim().trim_start_matches('*');
            if !atom.is_empty() && !atoms.iter().any(|known| known == atom) {
                atoms.push(atom.to_owned());
            }
        }
    }
    atoms
}

fn parse_simple_diacritic(source: &str, lines: &[SourceLine]) -> Option<SimpleDiacritic> {
    let line = lines.first()?;
    let code = line.code(source);
    let rest = code.strip_prefix("Diacritic")?.trim_start();
    let open = rest.find('[')?;
    let close = rest.rfind(']')?;
    if close < open || !rest[close + 1..].trim().is_empty() {
        return None;
    }
    let mut head = rest[..open].trim().to_owned();
    if head.contains("(floating)") || head.contains("(first)") {
        return None;
    }
    let before = head.contains("(before)");
    head = head.replace("(before)", "");
    let mark = head.trim().to_owned();
    let atoms = rest[open + 1..close]
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    (!mark.is_empty() && !atoms.is_empty()).then_some(SimpleDiacritic {
        mark,
        before,
        atoms,
    })
}

fn matrix_atoms(text: &str) -> Option<Vec<String>> {
    let open = text.find('[')?;
    let close = text.rfind(']')?;
    (close >= open).then(|| {
        text[open + 1..close]
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    })
}

#[derive(Debug, Clone, Copy)]
struct StatementChunk {
    start: usize,
    end: usize,
    explicit_kind: Option<DeferredKind>,
}

fn statement_chunks(source: &str, lines: &[SourceLine]) -> Vec<StatementChunk> {
    let mut chunks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        match line.kind {
            LineKind::BlockHeader(explicit_kind) => {
                let mut end = index + 1;
                while end < lines.len() && !starts_top_level_statement(lines[end].kind) {
                    end += 1;
                }
                // Comments and blank lines immediately before the next statement
                // remain independent instead of being swallowed by this block.
                while end > index + 1 && lines[end - 1].kind == LineKind::Blank {
                    end -= 1;
                }
                chunks.push(StatementChunk {
                    start: index,
                    end,
                    explicit_kind,
                });
                index = end;
            }
            LineKind::Declaration(explicit_kind) => {
                let end = declaration_end(source, lines, index);
                chunks.push(StatementChunk {
                    start: index,
                    end,
                    explicit_kind,
                });
                index = end;
            }
            LineKind::Blank | LineKind::Other => {
                chunks.push(StatementChunk {
                    start: index,
                    end: index + 1,
                    explicit_kind: None,
                });
                index += 1;
            }
        }
    }
    chunks
}

fn starts_top_level_statement(kind: LineKind) -> bool {
    matches!(kind, LineKind::Declaration(_) | LineKind::BlockHeader(_))
}

fn declaration_end(source: &str, lines: &[SourceLine], start: usize) -> usize {
    let mut balance = 0isize;
    let mut saw_delimiter = false;
    let mut index = start;
    loop {
        update_delimiter_balance(lines[index].code(source), &mut balance, &mut saw_delimiter);
        index += 1;
        if index == lines.len() || !saw_delimiter || balance <= 0 {
            return index;
        }
    }
}

fn update_delimiter_balance(code: &str, balance: &mut isize, saw_delimiter: &mut bool) {
    let mut escaped = false;
    for ch in code.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        match ch {
            '(' | '[' | '{' => {
                *balance += 1;
                *saw_delimiter = true;
            }
            ')' | ']' | '}' => *balance -= 1,
            _ => {}
        }
    }
}

fn source_lines(source: &str) -> Vec<SourceLine> {
    if source.is_empty() {
        return Vec::new();
    }

    let mut result = Vec::new();
    let mut start = 0;
    while start < source.len() {
        let newline = source[start..].find('\n').map(|relative| start + relative);
        let end = newline.map_or(source.len(), |at| at + 1);
        let mut content_end = newline.unwrap_or(source.len());
        if content_end > start && source.as_bytes()[content_end - 1] == b'\r' {
            content_end -= 1;
        }
        let comment = find_line_comment(&source[start..content_end]);
        let raw_code_end = comment.map_or(content_end, |relative| start + relative);
        let raw_code = &source[start..raw_code_end];
        let leading = raw_code.len() - raw_code.trim_start().len();
        let trailing = raw_code.trim_end().len();
        let code_start = start + leading;
        let code_end = start + trailing;
        let code = &source[code_start..code_end];
        let kind = classify_line(code);
        result.push(SourceLine {
            start,
            end,
            code_start,
            code_end,
            kind,
        });
        start = end;
    }
    result
}

fn find_line_comment(line: &str) -> Option<usize> {
    let mut escaped = false;
    for (offset, ch) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '#' {
            return Some(offset);
        }
    }
    None
}

fn classify_line(code: &str) -> LineKind {
    if code.is_empty() {
        return LineKind::Blank;
    }

    if starts_hyphenated_keyword(code, "Romanizer") {
        return LineKind::BlockHeader(Some(DeferredKind::Romanization));
    }
    if starts_keyword(code, "Deromanizer") || starts_keyword(code, "Romanizer") {
        return LineKind::BlockHeader(None);
    }
    if starts_keyword(code, "Syllables") {
        return LineKind::BlockHeader(Some(DeferredKind::Syllables));
    }
    if starts_keyword(code, "Diacritic") {
        return LineKind::Declaration(Some(DeferredKind::Diacritic));
    }
    if starts_keyword(code, "Element") {
        return LineKind::Declaration(Some(DeferredKind::UnsupportedSyntax));
    }
    if starts_keyword(code, "Feature") && code["Feature".len()..].trim_start().starts_with('(') {
        return LineKind::Declaration(Some(DeferredKind::Syllables));
    }

    for declaration in ["Feature", "Symbol", "Class"] {
        if starts_keyword(code, declaration) {
            return LineKind::Declaration(None);
        }
    }

    // Then:/Else: introduce branches inside a rule block, not a new rule.
    if code.ends_with(':')
        && !starts_keyword(code, "Then")
        && !starts_keyword(code, "Else")
        && !code.contains("=>")
    {
        LineKind::BlockHeader(None)
    } else {
        LineKind::Other
    }
}

fn starts_keyword(code: &str, keyword: &str) -> bool {
    let Some(prefix) = code.get(..keyword.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(keyword) {
        return false;
    }
    match code[keyword.len()..].chars().next() {
        None => true,
        Some(ch) => ch.is_whitespace() || ch == ':',
    }
}

fn starts_hyphenated_keyword(code: &str, keyword: &str) -> bool {
    code.get(..keyword.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(keyword))
        && code[keyword.len()..].starts_with('-')
}

/// The mark of a `Diacritic` declaration, however complex the rest of it is.
/// `parse_simple_diacritic` only answers for the shapes it can expand; this
/// answers for every diacritic, which is what deferral tracking needs.
fn diacritic_mark(source: &str, lines: &[SourceLine]) -> Option<String> {
    let code = lines.first()?.code(source);
    let rest = code.strip_prefix("Diacritic")?.trim_start();
    let head = rest.split('[').next().unwrap_or(rest);
    let mark = head
        .replace("(before)", "")
        .replace("(first)", "")
        .replace("(floating)", "")
        .trim()
        .to_owned();
    (!mark.is_empty()).then_some(mark)
}

/// A statement that spells a mark whose `Diacritic` declaration was deferred.
///
/// The mark itself still converts, but as an *opaque* symbol: qy never learns
/// the features the diacritic carried, so the statement would silently mean
/// something weaker than it says. Deferring it keeps that visible.
fn statement_uses_deferred_diacritic(
    source: &str,
    lines: &[SourceLine],
    deferred: &[(String, DeferredKind)],
) -> Option<DeferredKind> {
    lines.iter().find_map(|line| {
        let code = line.code(source);
        deferred
            .iter()
            .find(|(mark, _)| code.contains(mark.as_str()))
            .map(|(_, kind)| *kind)
    })
}

fn statement_has_unsupported_syntax(source: &str, lines: &[SourceLine]) -> bool {
    let is_rule_block = matches!(
        lines.first().map(|line| line.kind),
        Some(LineKind::BlockHeader(_))
    );
    let mut declaration_text = String::new();

    for line in lines {
        let code = line.code(source);
        declaration_text.push_str(code);
        declaration_text.push(' ');

        if starts_keyword(code, "Then") || starts_keyword(code, "Else") {
            let header = code.split_once(':').map_or(code, |(header, _)| header);
            if header
                .split_whitespace()
                .skip(1)
                .any(|modifier| !modifier.eq_ignore_ascii_case("propagate"))
            {
                // Block-local filters and ltr/rtl/defer/etc. need modifier IR;
                // retaining a marker that qy's parser cannot honor would be a
                // silent semantic change.
                return true;
            }
        }

        if code.contains('\\')
            || starts_keyword(code, "include")
            || has_unsupported_dollar(code)
            || has_bang_outside_matrix(code)
        {
            return true;
        }
        if is_rule_block && (code.contains('(') || code.contains(')')) && !only_capture_groups(code)
        {
            // Groups and numerical repeater ranges need the full LSC matcher AST.
            // A flat group closed by a capture, `( … )$1`, maps to qy `( … )%1`.
            return true;
        }
        if matches!(line.kind, LineKind::BlockHeader(_)) {
            let header = code.split_once(':').map_or(code, |(header, _)| header);
            if header.split_whitespace().skip(1).any(|word| {
                ["ltr", "rtl", "defer", "cleanup"]
                    .iter()
                    .any(|modifier| word.eq_ignore_ascii_case(modifier))
                    || word.starts_with('@')
            }) {
                return true;
            }
        }
    }

    let first = lines
        .first()
        .map(|line| line.code(source))
        .unwrap_or_default();
    if starts_keyword(first, "Feature") && !declaration_text.contains('(') {
        return true;
    }
    if starts_keyword(first, "Symbol") && declaration_text.contains(',') {
        return true;
    }
    if starts_keyword(first, "Class") && declaration_text.contains('@') {
        return true;
    }
    false
}

/// Whether every parenthesis in `code` belongs to a flat capture group: no
/// nesting, and each `)` immediately followed by `$` and a digit.
fn only_capture_groups(code: &str) -> bool {
    let mut open = false;
    let mut chars = code.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '(' if open => return false,
            '(' => open = true,
            ')' if !open => return false,
            ')' => {
                open = false;
                if chars.next() != Some('$') || !chars.peek().is_some_and(char::is_ascii_digit) {
                    return false;
                }
            }
            _ => {}
        }
    }
    !open
}

fn has_unsupported_dollar(code: &str) -> bool {
    let mut matrix_depth = 0usize;
    let mut chars = code.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '[' => matrix_depth += 1,
            ']' => matrix_depth = matrix_depth.saturating_sub(1),
            '$' => {
                let rest = &code[offset + ch.len_utf8()..];
                let next = rest.chars().next();
                let repeated_between_words = rest.strip_prefix('$').is_some_and(|suffix| {
                    suffix
                        .chars()
                        .next()
                        .is_some_and(|next| matches!(next, '?' | '*' | '+'))
                });
                // `$1` captures convert to qy `%1`; `$.1` also copies syllable
                // structure, which stays deferred.
                if (rest.starts_with('$')
                    && (repeated_between_words || !code[..offset].contains('/')))
                    || next == Some('.')
                    || (matrix_depth == 0 && next.is_some_and(char::is_alphabetic))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn has_bang_outside_matrix(code: &str) -> bool {
    let mut matrix_depth = 0usize;
    for ch in code.chars() {
        match ch {
            '[' => matrix_depth += 1,
            ']' => matrix_depth = matrix_depth.saturating_sub(1),
            '!' if matrix_depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn statement_span(source: &str, lines: &[SourceLine]) -> SourceSpan {
    let first = lines
        .iter()
        .find(|line| line.code_start < line.code_end)
        .copied()
        .unwrap_or(lines[0]);
    let last = lines
        .iter()
        .rev()
        .find(|line| line.code_start < line.code_end)
        .copied()
        .unwrap_or(*lines.last().expect("a statement has at least one line"));
    SourceSpan {
        start: source_position(source, first.code_start),
        end: source_position(source, last.code_end),
    }
}

fn source_position(source: &str, offset: usize) -> SourcePosition {
    let prefix = &source[..offset];
    let line_start = prefix.rfind('\n').map_or(0, |at| at + 1);
    SourcePosition {
        offset,
        line: prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
        column: source[line_start..offset].chars().count() + 1,
    }
}

fn transform_fragment(fragment: &str, output: &mut String, matrix_depth: &mut usize) {
    let mut offset = 0;
    while offset < fragment.len() {
        let ch = fragment[offset..]
            .chars()
            .next()
            .expect("offset is on a character boundary");
        let width = ch.len_utf8();
        match ch {
            '\\' => {
                output.push(ch);
                offset += width;
                if offset < fragment.len() {
                    let escaped = fragment[offset..]
                        .chars()
                        .next()
                        .expect("offset is on a character boundary");
                    output.push(escaped);
                    offset += escaped.len_utf8();
                }
            }
            '#' => {
                let rest = &fragment[offset + width..];
                let comment_len = rest.find(['\r', '\n']).unwrap_or(rest.len());
                output.push_str("/*");
                output.push_str(&sanitize_block_comment(&rest[..comment_len]));
                output.push_str(" */");
                offset += width + comment_len;
            }
            '[' => {
                *matrix_depth += 1;
                output.push(ch);
                offset += width;
            }
            ']' => {
                *matrix_depth = matrix_depth.saturating_sub(1);
                output.push(ch);
                offset += width;
            }
            // `~$1` ignores floating diacritics, which qy keeps on melody tiers;
            // plain `%1` already copies segments only (qy reserves `~` for links).
            '~' if fragment[offset + width..]
                .strip_prefix('$')
                .is_some_and(|rest| rest.starts_with(|next: char| next.is_ascii_digit())) =>
            {
                offset += width;
            }
            '$' => {
                let rest = &fragment[offset + width..];
                if rest.starts_with('$') {
                    // Lexurgy and qy both distinguish a real between-word seam
                    // from an ordinary word edge, but spell it differently.
                    output.push_str("##");
                    offset += 2;
                } else {
                    let next = rest.chars().next();
                    if *matrix_depth > 0 && next.is_some_and(char::is_alphabetic) {
                        output.push('α');
                    } else if next.is_some_and(|next| next.is_ascii_digit()) {
                        // Lexurgy `$1` is qy `%1` (qy keeps `$` free; see tutorial 04).
                        output.push('%');
                    } else if next == Some('.') {
                        // `$.1` is deferred before conversion reaches here.
                        output.push('$');
                    } else {
                        output.push('#');
                    }
                    offset += width;
                }
            }
            _ => {
                output.push(ch);
                offset += width;
            }
        }
    }
}

fn statement_uses_between_word_environment(source: &str, lines: &[SourceLine]) -> bool {
    lines.iter().any(|line| line.code(source).contains("$$"))
}

fn transform_phrase_rule_block(
    source: &str,
    lines: &[SourceLine],
    output: &mut String,
    matrix_depth: &mut usize,
) {
    let header = lines[0];
    let header_text = &source[header.start..header.end];
    let newline = if header_text.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    transform_fragment(header_text, output, matrix_depth);
    if !header_text.ends_with('\n') {
        output.push_str(newline);
    }

    let indentation = lines
        .iter()
        .skip(1)
        .find(|line| !line.code(source).is_empty())
        .map(|line| &source[line.start..line.code_start])
        .filter(|indentation| !indentation.is_empty())
        .unwrap_or("    ");
    output.push_str(indentation);
    output.push_str("stage: phrase");
    output.push_str(newline);

    let end = lines.last().expect("a rule block has a header").end;
    if header.end < end {
        transform_fragment(&source[header.end..end], output, matrix_depth);
    }
}

fn comment_out_deferred(
    source: &str,
    kind: DeferredKind,
    position: SourcePosition,
    output: &mut String,
) {
    let mut first = true;
    for line in source.split_inclusive('\n') {
        let (content, newline) = if let Some(content) = line.strip_suffix("\r\n") {
            (content, "\r\n")
        } else if let Some(content) = line.strip_suffix('\n') {
            (content, "\n")
        } else {
            (line, "")
        };

        if content.trim().is_empty() {
            output.push_str(content);
        } else {
            output.push_str("/* lexurgy-deferred ");
            if first {
                output.push_str(kind.as_str());
                output.push_str(" at ");
                output.push_str(&position.line.to_string());
                output.push(':');
                output.push_str(&position.column.to_string());
                output.push_str(" | ");
            } else {
                output.push_str("| ");
            }
            output.push_str(&sanitize_block_comment(content));
            output.push_str(" */");
            first = false;
        }
        output.push_str(newline);
    }
}

fn comment_out_expanded(source: &str, output: &mut String) {
    for line in source.split_inclusive('\n') {
        let (content, newline) = if let Some(content) = line.strip_suffix("\r\n") {
            (content, "\r\n")
        } else if let Some(content) = line.strip_suffix('\n') {
            (content, "\n")
        } else {
            (line, "")
        };
        if content.trim().is_empty() {
            output.push_str(content);
        } else {
            output.push_str("/* lexurgy-expanded diacritic | ");
            output.push_str(&sanitize_block_comment(content));
            output.push_str(" */");
        }
        output.push_str(newline);
    }
}

fn sanitize_block_comment(text: &str) -> String {
    text.replace("*/", "* /")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_indented_expression_belongs_to_its_rule_chunk() {
        let source = concat!(
            "Symbol a\n",
            "Class vowel {a}\n",
            "sweep-one LTR:\n",
            "    a => a\n",
            "sweep-two Rtl:\n",
            "    a => a\n",
            "saved Defer:\n",
            "    a => a\n",
            "persistent Cleanup:\n",
            "    a => a\n",
            "element-filter @vowel:\n",
            "    a => a\n",
        );
        let lines = source_lines(source);
        let chunks = statement_chunks(source, &lines);

        assert_eq!(lines.len(), 12);
        assert_eq!(lines[11].kind, LineKind::Other);
        assert_eq!(chunks.len(), 7, "lines={lines:?}, chunks={chunks:?}");
        assert_eq!((chunks[6].start, chunks[6].end), (10, 12));
        assert_eq!(lines[11].end, source.len());

        let converted = convert_lsc(source, ConversionOptions::default()).unwrap();
        assert!(converted
            .output
            .ends_with("/* lexurgy-deferred |     a => a */\n"));
    }
}
