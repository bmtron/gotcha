use clap::Parser;
use git2::Repository;
use std::fs;
use std::path::PathBuf;
use std::{collections::HashMap, path};
use tree_sitter::{Query, QueryCursor, StreamingIterator};

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    #[arg(short, long)]
    repo: String,
}

struct ParserParams {
    parser: tree_sitter::Parser,
    query: Query,
    repo: String,
    source_file: Option<String>,
}

#[derive(Debug)]
enum GitStatus {
    New,
    Modified,
    Invalid,
}
fn main() {
    let args = Args::parse();

    let repo = args.repo;
    let language = tree_sitter_c_sharp::LANGUAGE;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&language.into())
        .expect("failed to load C# grammar");
    let query = Query::new(&language.into(), "(method_declaration) @method").expect("bad query");
    let mut params: ParserParams = ParserParams {
        parser,
        query,
        repo,
        source_file: None,
    };

    init_repo_diff_scan(&mut params);
}

fn parse_and_find_gotchas(parse_params: &mut ParserParams) {
    let dir = PathBuf::from(parse_params.repo.clone());
    let full_path = dir.join(parse_params.source_file.as_deref().unwrap_or("NOFILE"));

    let source_code = fs::read_to_string(&full_path).expect("couldn't read file");

    let tree = parse_params
        .parser
        .parse(&source_code, None)
        .expect("failed to parse");

    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(
        &parse_params.query,
        tree.root_node(),
        source_code.as_bytes(),
    );

    while let Some(m) = matches.next() {
        for capture in m.captures {
            let node = capture.node;
            let start_line = node.start_position().row;
            let end_line = node.end_position().row;

            if start_line > 0 {
                let prev_line = source_code.lines().nth(start_line - 1).unwrap_or("");
                if prev_line.contains("@gotcha") {
                    let name = method_name(node, &source_code);
                    println!(
                        "⚠ {} spans lines {}-{} -- {}",
                        name,
                        start_line + 1,
                        end_line + 1,
                        prev_line.trim()
                    );
                }
            }
        }
    }
}

fn init_repo_scan(parse_params: &mut ParserParams) {
    let repo = match Repository::open(parse_params.repo.clone()) {
        Ok(repo) => repo,
        Err(e) => panic!("failed to open: {}", e),
    };
    let statuses = repo.statuses(None).unwrap();

    for x in statuses.iter() {
        let y = x.status();
        let mut current_status = GitStatus::Invalid;
        if y.is_index_new() {
            current_status = GitStatus::New;
        }
        if y.is_index_modified() {
            current_status = GitStatus::Modified;
        }

        match current_status {
            GitStatus::New | GitStatus::Modified => {
                parse_params.source_file = Some(String::from(x.path().unwrap()));
                parse_and_find_gotchas(parse_params)
            }
            GitStatus::Invalid => {
                println!("There are no files in this repo in a valid state for finding gotchas.")
            }
        }
    }
}

fn method_name(node: tree_sitter::Node, source: &str) -> String {
    node.child_by_field_name("name")
        .and_then(|n| n.utf8_text(source.as_bytes()).ok())
        .unwrap_or("<unknown>")
        .to_string()
}

fn init_repo_diff_scan(parse_params: &mut ParserParams) {
    let repo = match Repository::open(parse_params.repo.clone()) {
        Ok(repo) => repo,
        Err(e) => panic!("failed to open: {}", e),
    };
    let statuses = repo.statuses(None).unwrap();
    let head_tree = repo.head().unwrap().peel_to_tree().unwrap();
    let index = repo.index().unwrap();
    let diff = repo
        .diff_tree_to_index(Some(&head_tree), Some(&index), None)
        .unwrap();

    let mut changed_lines: HashMap<String, Vec<usize>> = HashMap::new();

    diff.foreach(
        &mut |_delta, _progress| true,
        None,
        None,
        Some(&mut |delta, _hunk, line| {
            if let Some(new_lineno) = line.new_lineno() {
                if let Some(path) = delta.new_file().path() {
                    changed_lines
                        .entry(path.to_string_lossy().to_string())
                        .or_default()
                        .push(new_lineno as usize);
                }
            }
            true
        }),
    )
    .unwrap();
    for x in statuses.iter() {
        let y = x.status();
        let mut current_status = GitStatus::Invalid;

        if y.is_index_new() {
            current_status = GitStatus::New;
        }
        if y.is_index_modified() {
            current_status = GitStatus::Modified;
        }

        match current_status {
            GitStatus::New | GitStatus::Modified => {
                parse_params.source_file = Some(String::from(x.path().unwrap()));
                parse_diff_and_find_gotchas(parse_params, &changed_lines)
            }
            GitStatus::Invalid => {
                println!("There are no files in this repo in a valid state for finding gotchas.")
            }
        }
    }
}

fn parse_diff_and_find_gotchas(
    parse_params: &mut ParserParams,
    changed_lines: &HashMap<String, Vec<usize>>,
) {
    let dir = PathBuf::from(parse_params.repo.clone());
    let full_path = dir.join(parse_params.source_file.as_deref().unwrap_or("NOFILE"));

    let source_code = fs::read_to_string(&full_path).expect("couldn't read file");

    let tree = parse_params
        .parser
        .parse(&source_code, None)
        .expect("failed to parse");

    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(
        &parse_params.query,
        tree.root_node(),
        source_code.as_bytes(),
    );

    while let Some(m) = matches.next() {
        for capture in m.captures {
            let node = capture.node;
            let start_line = node.start_position().row;
            let end_line = node.end_position().row;

            let name = method_name(node, &source_code);
            let overlaps = changed_lines
                .get(parse_params.source_file.as_deref().unwrap())
                .map(|lines| {
                    //        println!("lines: {:?}", lines);
                    lines
                        .iter()
                        .any(|&l| l >= start_line + 1 && l <= end_line + 1)
                })
                .unwrap_or(false);

            if start_line > 0 {
                let prev_line = source_code.lines().nth(start_line - 1).unwrap_or("");
                if prev_line.contains("@gotcha") && overlaps {
                    println!(
                        "⚠ {} spans lines {}-{} -- {}",
                        name,
                        start_line + 1,
                        end_line + 1,
                        prev_line.trim()
                    );
                }
            }
        }
    }
}

fn diff_tester() {
    let repo = String::from("/home/bmtron/projects/rust-stuff/gotcha_test_repo");
    let language = tree_sitter_c_sharp::LANGUAGE;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&language.into())
        .expect("failed to load C# grammar");
    let query = Query::new(&language.into(), "(method_declaration) @method").expect("bad query");
    let mut params: ParserParams = ParserParams {
        parser,
        query,
        repo,
        source_file: None,
    };

    init_repo_diff_scan(&mut params);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repo_handler() {
        let path = String::from("/home/bmtron/projects/rust-stuff/gotcha_test_repo");
    }

    #[test]
    fn diff_test() {
        diff_tester();
    }
}
