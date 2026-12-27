use super::*;

/// One line for each symbol: `start-end kind Parent.name`.
fn listed(language: Language, source: &str) -> Vec<String> {
    outline(language, source)
        .unwrap()
        .iter()
        .map(|s| {
            let kind = kind_name(s.kind);
            format!("{}-{} {kind} {}", s.start, s.end, full_name(s))
        })
        .collect()
}

const RUST: &str = r#"use std::fmt;

/// Doc.
#[derive(Debug)]
pub struct Store<T> {
    items: Vec<T>,
}

impl<T> Store<T> {
    const LIMIT: usize = 3;

    #[inline]
    pub fn open(&self) -> usize {
        const LOCAL: usize = 1;
        fn helper() {}
        LOCAL
    }
}

impl<T> fmt::Display for Store<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { Ok(()) }
}

trait Shape {
    type Unit;
    fn area(&self) -> f64;
}

enum Color { Red }
type Alias = u8;
static NAME: &str = "x";
macro_rules! shout { () => {} }

mod inner {
    pub fn deep() {}
}
mod elsewhere;
"#;

const GO: &str = r#"package main

type Store struct {
	items []int
}

type Reader interface {
	Read(p []byte) (int, error)
}

type (
	ID   int
	Name = string
)

const Limit = 3

var (
	ErrOne, ErrTwo = f()
	_              Reader = nil
)

func (s *Store) Open(name string) error {
	local := func() {}
	const inner = 1
	return nil
}

func (s Pair[K, V]) Key() K { return s.k }

func main() {
}
"#;

const PYTHON: &str = r#"import os

LIMIT = 3
other = 4

@dataclass
class Store:
    SIZE = 1

    @property
    def open(self):
        LOCAL = 1

        def helper():
            pass

        return helper

    async def close(self): ...


def main():
    pass
"#;

const JAVASCRIPT: &str = r#"import x from "x";

export const LIMIT = 3;
let changing = 1;

export class Store extends Base {
  #count = 0;
  handler = () => {
    this.open();
  };
  constructor() { super(); }
  static open(name) {
    const local = 1;
    function helper() {}
    return local;
  }
}

function* walk() {}
export const run = async (a) => {
  return a;
};
const api = {
  get() {},
  "put": () => {},
  size: 3,
};
exports.legacy = function () {};
export default function () {}
call({ onClick: () => {} });
const { a, b } = api;
"#;

const TYPESCRIPT: &str = r#"export interface Shape {
  area(): number;
  name: string;
}

@Component({ x: 1 })
export class Store<T> {
  private items: T[] = [];
  @Input()
  open(name: string): void {}
  save = async (): Promise<void> => {};
}

export abstract class Base {
  abstract run(): void;
}

export enum Color { Red }
export type Id = string | number;
declare function outside(x: number): void;
namespace Tools {
  export function hammer() {}
}
function over(a: string): void;
function over(a: any) {}
"#;

const TSX: &str = r#"export const LIMIT: number = 3;

export function Button({ label }: Props) {
  const onClick = () => {
    alert(label);
  };
  return <button onClick={onClick}>{label}</button>;
}

const Card = memo(() => <div className="a" />);
export default () => <Card />;
"#;

const SWIFT: &str = r#"import SwiftUI

let limit = 3

@MainActor
final class Store: ObservableObject {
    static let shared = Store()
    @Published var items: [Int] = []
    var count: Int { items.count }

    init(name: String) {
        let local = 1
    }

    deinit {}

    func open(_ name: String) throws -> Int {
        return 1
    }
}

struct Pair<T> {
    typealias Key = T
    subscript(index: Int) -> Int { 0 }
}

enum Color { case red }

protocol Shape {
    func area() -> Double
}

extension Array where Element == Int {
    func total() -> Int { 0 }
}

actor Worker {}

func main() {}
"#;

#[test]
fn rust_symbols() {
    assert_eq!(
        listed(Language::Rust, RUST),
        [
            "4-7 struct Store",
            "10-10 constant Store.LIMIT",
            "12-17 method Store.open",
            "15-15 function Store.open.helper",
            "21-21 method Store.fmt",
            "24-27 trait Shape",
            "26-26 method Shape.area",
            "29-29 enum Color",
            "30-30 type Alias",
            "31-31 constant NAME",
            "32-32 function shout",
            "34-36 module inner",
            "35-35 function inner.deep",
        ]
    );
}

#[test]
fn go_symbols() {
    assert_eq!(
        listed(Language::Go, GO),
        [
            "3-5 struct Store",
            "7-9 interface Reader",
            "8-8 method Reader.Read",
            "12-12 type ID",
            "13-13 type Name",
            "16-16 constant Limit",
            "19-19 constant ErrOne",
            "19-19 constant ErrTwo",
            "23-27 method Store.Open",
            "29-29 method Pair.Key",
            "31-32 function main",
        ]
    );
}

#[test]
fn python_symbols() {
    assert_eq!(
        listed(Language::Python, PYTHON),
        [
            "3-3 constant LIMIT",
            "6-18 class Store",
            "8-8 constant Store.SIZE",
            "10-17 method Store.open",
            "14-15 function Store.open.helper",
            "19-19 method Store.close",
            "22-23 function main",
        ]
        .map(|line| line.replace("6-18 class", "6-19 class"))
    );
}

#[test]
fn javascript_symbols() {
    assert_eq!(
        listed(Language::JavaScript, JAVASCRIPT),
        [
            "3-3 constant LIMIT",
            "6-17 class Store",
            "8-10 method Store.handler",
            "11-11 method Store.constructor",
            "12-16 method Store.open",
            "14-14 function Store.open.helper",
            "19-19 function walk",
            "20-22 function run",
            "23-27 constant api",
            "24-24 method api.get",
            "25-25 method api.put",
            "28-28 function legacy",
            "29-29 function default",
        ]
    );
}

#[test]
fn typescript_symbols() {
    assert_eq!(
        listed(Language::TypeScript, TYPESCRIPT),
        [
            "1-4 interface Shape",
            "2-2 method Shape.area",
            "6-12 class Store",
            "9-10 method Store.open",
            "11-11 method Store.save",
            "14-16 class Base",
            "15-15 method Base.run",
            "18-18 enum Color",
            "19-19 type Id",
            "20-20 function outside",
            "21-23 module Tools",
            "22-22 function Tools.hammer",
            "24-24 function over",
            "25-25 function over",
        ]
    );
}

#[test]
fn tsx_symbols() {
    assert_eq!(
        listed(Language::Tsx, TSX),
        [
            "1-1 constant LIMIT",
            "3-8 function Button",
            "4-6 function Button.onClick",
            "10-10 constant Card",
            "11-11 function default",
        ]
    );
}

#[test]
fn swift_symbols() {
    assert_eq!(
        listed(Language::Swift, SWIFT),
        [
            "3-3 constant limit",
            "5-20 class Store",
            "7-7 constant Store.shared",
            "9-9 method Store.count",
            "11-13 method Store.init",
            "15-15 method Store.deinit",
            "17-19 method Store.open",
            "22-25 struct Pair",
            "23-23 type Pair.Key",
            "24-24 method Pair.subscript",
            "27-27 enum Color",
            "29-31 interface Shape",
            "30-30 method Shape.area",
            "34-34 method Array.total",
            "37-37 class Worker",
            "39-39 function main",
        ]
    );
}

#[test]
fn finds_by_name_and_by_parent() {
    let find = |name: &str| -> Vec<usize> {
        find_symbol(Language::Rust, RUST, name)
            .unwrap()
            .iter()
            .map(|s| s.start)
            .collect()
    };
    assert_eq!(find("open"), [12]);
    assert_eq!(find("Store.open"), [12]);
    assert_eq!(find("open.helper"), [15]);
    assert_eq!(find("Shape.open"), [0; 0]);
    assert_eq!(find("tore.open"), [0; 0]);
}

#[test]
fn encloses_in_every_language() {
    for (language, source, line, name) in [
        (Language::Rust, RUST, 14, "Store.open"),
        (Language::Go, GO, 25, "Store.Open"),
        (Language::Python, PYTHON, 11, "Store.open"),
        (Language::JavaScript, JAVASCRIPT, 13, "Store.open"),
        (Language::TypeScript, TYPESCRIPT, 3, "Shape"),
        (Language::Tsx, TSX, 5, "Button.onClick"),
        (Language::Swift, SWIFT, 12, "Store.init"),
    ] {
        let symbol = enclosing(language, source, line).unwrap().unwrap();
        assert_eq!(full_name(&symbol), name, "{language:?}");
    }
    assert_eq!(enclosing(Language::Rust, RUST, 1).unwrap(), None);
}

#[test]
fn every_sample_is_free_of_errors() {
    for (name, source) in SAMPLES {
        let report = check(Path::new(name), None, source);
        assert_eq!(report.status, SyntaxStatus::Clean, "{name}: {report:?}");
    }
}

const SAMPLES: [(&str, &str); 7] = [
    ("a.rs", RUST),
    ("a.go", GO),
    ("a.py", PYTHON),
    ("a.js", JAVASCRIPT),
    ("a.ts", TYPESCRIPT),
    ("a.tsx", TSX),
    ("a.swift", SWIFT),
];

/// Something broken to add at the end, and something fine.
const BROKEN: [(&str, &str, &str); 7] = [
    ("a.rs", "fn broken( {\n", "fn fine() {}\n"),
    ("a.go", "func broken( {\n", "func fine() {}\n"),
    (
        "a.py",
        "def broken(:\n    pass\n",
        "def fine():\n    pass\n",
    ),
    ("a.js", "function broken( {\n", "function fine() {}\n"),
    ("a.ts", "function broken( {\n", "function fine() {}\n"),
    ("a.tsx", "function broken( {\n", "function fine() {}\n"),
    ("a.swift", "func broken( {\n", "func fine() {}\n"),
];

#[test]
fn check_reports_errors_that_a_change_introduced() {
    for ((name, source), (_, broken, _)) in SAMPLES.into_iter().zip(BROKEN) {
        let after = format!("{source}{broken}");
        let report = check(Path::new(name), Some(source), &after);
        assert_eq!(report.status, SyntaxStatus::NewErrors, "{name}");
        assert!(!report.errors.is_empty(), "{name}");
        let first = source.lines().count();
        assert!(
            report.errors.iter().any(|e| e.line > first),
            "{name}: {report:?}"
        );
    }
}

#[test]
fn check_ignores_errors_that_were_there_before() {
    for ((name, source), (_, broken, fine)) in SAMPLES.into_iter().zip(BROKEN) {
        let before = format!("{source}{broken}");
        // The change is above the old error, so its line moves.
        let first = match name {
            "a.ts" => 0,
            _ => source.find('\n').unwrap() + 1,
        };
        let after = format!("{}{fine}{}{broken}", &source[..first], &source[first..]);
        let report = check(Path::new(name), Some(&before), &after);
        assert_eq!(report.status, SyntaxStatus::Clean, "{name}: {report:?}");
        // Fixing it is clean too.
        let report = check(Path::new(name), Some(&before), source);
        assert_eq!(report.status, SyntaxStatus::Clean, "{name}: {report:?}");
    }
}

#[test]
fn check_sees_a_second_error_next_to_an_old_one() {
    let before = "fn a() { let x = ; }\nfn b() {}\n";
    let after = "fn a() { let x = ; }\nfn b() { let y = ; }\n";
    let report = check(Path::new("a.rs"), Some(before), after);
    assert_eq!(report.status, SyntaxStatus::NewErrors);
    assert_eq!(report.errors[0].line, 2, "{report:?}");
    assert_eq!(report.errors.len(), 1);
}

#[test]
fn check_says_what_is_missing() {
    let after = "fn a() {\n    let x = 1\n}\n";
    let report = check(Path::new("a.rs"), Some("fn a() {}\n"), after);
    assert_eq!(report.errors[0].message, "missing `;`");
    assert_eq!(report.errors[0].line, 2);
}

#[test]
fn values_inside_unnamed_functions_are_left_out() {
    let source = "describe(() => {\n  const x = 1;\n  function helper() {}\n});\n";
    assert_eq!(
        listed(Language::JavaScript, source),
        ["3-3 function helper"]
    );
    let source = "package a\nvar run = func() {\n\tvar x = 1\n}\n";
    assert_eq!(listed(Language::Go, source), ["2-4 constant run"]);
}

#[test]
fn check_leaves_other_files_alone() {
    let report = check(Path::new("a.txt"), None, "fn (");
    assert_eq!(report.status, SyntaxStatus::Unsupported);
    let huge = " ".repeat(MAX_PARSE_BYTES + 1);
    let report = check(Path::new("a.rs"), None, &huge);
    assert_eq!(report.status, SyntaxStatus::Unsupported);
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let source = format!("const X: u8 = {}1;\nfn f() {{}}", "1 + ".repeat(20_000));
    assert_eq!(outline(Language::Rust, &source).unwrap().len(), 2);
}
