//! Command-line runner and Lexurgy source converter.

use std::process::ExitCode;

use tshiatun_core::repr::notation;
use tshiatun_dsl::lexurgy::{convert_lsc, ConversionOptions, DiagnosticSeverity};
use tshiatun_dsl::{build_phrases, compile, run_program, surface_phrase, Program};

const USAGE: &str = "usage:
  tshiatun [--trace] <rules.qy> <words.txt>
  tshiatun convert lexurgy [--strict] [-o <output.qy>] <input.lsc>
  tshiatun --help | --version

`convert lexurgy` converts supported segmental Lexurgy syntax to qy.
Without -o, converted source is written to stdout. Deferred constructs are
preserved as comments with warnings; --strict rejects them instead.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "convert") {
        convert_command(&args[1..])
    } else {
        run_command(&args)
    }
}

fn run_command(args: &[String]) -> ExitCode {
    let mut trace = false;
    let mut paths: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--trace" => trace = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("tshiatun {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            option if option.starts_with('-') => {
                eprintln!("error: unknown option: {option}\n{USAGE}");
                return ExitCode::from(2);
            }
            path => paths.push(path),
        }
    }
    let [rules_path, words_path] = paths.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };

    let source = match std::fs::read_to_string(rules_path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("error: cannot read {rules_path}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let words = match std::fs::read_to_string(words_path) {
        Ok(words) => words,
        Err(error) => {
            eprintln!("error: cannot read {words_path}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let program = match compile(&source) {
        Ok(program) => program,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };

    for line in words.lines() {
        let word_text = line.trim();
        if word_text.is_empty() || word_text.starts_with("/*") {
            continue;
        }
        let phrases = match build_phrases(&program, word_text) {
            Ok(phrases) => phrases,
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::FAILURE;
            }
        };
        if trace {
            println!("*{word_text}");
        }
        let mut outputs = Vec::with_capacity(phrases.len());
        for (phrase_index, phrase) in phrases.into_iter().enumerate() {
            if trace {
                let label = if phrase_index == 0 {
                    "input"
                } else {
                    "input ||"
                };
                println!("  {:<14} {}", label, render_trace(&program, &phrase));
            }
            let fallback = phrase.clone();
            let steps = match run_program(&program, phrase) {
                Ok(steps) => steps,
                Err(error) => {
                    eprintln!("error: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let last = steps
                .last()
                .map(|step| step.word.clone())
                .unwrap_or(fallback);
            if trace {
                for step in &steps {
                    let issues = if step.issues.is_empty() {
                        String::new()
                    } else {
                        format!("   [{} issue(s)]", step.issues.len())
                    };
                    println!(
                        "  {:<14} {}{}",
                        step.rule,
                        render_trace(&program, &step.word),
                        issues
                    );
                }
            }
            match surface_phrase(&program, &last) {
                Ok(output) => outputs.push(output),
                Err(error) => {
                    eprintln!("error: spell-out: {error}");
                    return ExitCode::FAILURE;
                }
            }
        }
        let output = outputs.join(" || ");
        if trace {
            println!("  {:<14} {output}\n", "output");
        } else {
            println!("{output}");
        }
    }
    ExitCode::SUCCESS
}

fn convert_command(args: &[String]) -> ExitCode {
    if args
        .first()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if !args.first().is_some_and(|arg| arg == "lexurgy") {
        eprintln!("error: expected `convert lexurgy`\n{USAGE}");
        return ExitCode::from(2);
    }

    let mut strict = false;
    let mut output_path: Option<&str> = None;
    let mut input_path: Option<&str> = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--strict" => strict = true,
            "--output" | "-o" => {
                index += 1;
                let Some(path) = args.get(index) else {
                    eprintln!("error: --output requires a path\n{USAGE}");
                    return ExitCode::from(2);
                };
                output_path = Some(path);
            }
            option if option.starts_with('-') => {
                eprintln!("error: unknown conversion option: {option}\n{USAGE}");
                return ExitCode::from(2);
            }
            path if input_path.is_none() => input_path = Some(path),
            path => {
                eprintln!("error: unexpected path: {path}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
        index += 1;
    }

    let Some(input_path) = input_path else {
        eprintln!("error: missing input .lsc path\n{USAGE}");
        return ExitCode::from(2);
    };
    let source = match std::fs::read_to_string(input_path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("error: cannot read {input_path}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let options = if strict {
        ConversionOptions::strict()
    } else {
        ConversionOptions::default()
    };
    let converted = match convert_lsc(&source, options) {
        Ok(converted) => converted,
        Err(error) => {
            for diagnostic in error.diagnostics {
                eprintln!(
                    "{input_path}:{}:{}: error: {}",
                    diagnostic.span.start.line, diagnostic.span.start.column, diagnostic.message
                );
            }
            return ExitCode::FAILURE;
        }
    };

    for diagnostic in &converted.diagnostics {
        let severity = match diagnostic.severity {
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Error => "error",
        };
        eprintln!(
            "{input_path}:{}:{}: {severity}: {}",
            diagnostic.span.start.line, diagnostic.span.start.column, diagnostic.message
        );
    }

    if let Err(error) = compile(&converted.output) {
        eprintln!(
            "error: converted qy does not compile; the Lexurgy construct needs an explicit \
             compatibility rule: {error}"
        );
        return ExitCode::FAILURE;
    }

    if let Some(output_path) = output_path {
        if let Err(error) = std::fs::write(output_path, converted.output) {
            eprintln!("error: cannot write {output_path}: {error}");
            return ExitCode::FAILURE;
        }
    } else {
        print!("{}", converted.output);
    }
    ExitCode::SUCCESS
}

fn render_trace(program: &Program, word: &tshiatun_core::repr::word::Word) -> String {
    let mut output = notation::render_skeleton(word, &program.env.syms);
    for tier in &word.melodies {
        let rendered = notation::render_tier(tier, &program.env.vals);
        if !rendered.is_empty() {
            output.push_str("  |  ");
            output.push_str(&rendered);
        }
    }
    output
}
