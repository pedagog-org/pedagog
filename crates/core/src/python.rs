//! Python module names in a pytest assignment's files, for its upload warnings:
//! a test file named like a student's module, and a student's module named
//! like one of Python's own.

use std::collections::BTreeMap;

use crate::recipe::render::AssignmentFiles;

/// The standard library's public top-level modules: `sys.stdlib_module_names`
/// of Python 3.12 and 3.15 without `_`-names, plus those removed in 3.12
/// (`asynchat`, `asyncore`, `distutils`, `imp`, `smtpd`). Sorted (bytewise).
#[rustfmt::skip]
pub const STDLIB_MODULES: &[&str] = &[
    "abc", "aifc", "annotationlib", "antigravity", "argparse", "array", "ast", "asynchat",
    "asyncio", "asyncore", "atexit", "audioop", "base64", "bdb", "binascii", "bisect",
    "builtins", "bz2", "cProfile", "calendar", "cgi", "cgitb", "chunk", "cmath", "cmd", "code",
    "codecs", "codeop", "collections", "colorsys", "compileall", "compression", "concurrent",
    "configparser", "contextlib", "contextvars", "copy", "copyreg", "crypt", "csv", "ctypes",
    "curses", "dataclasses", "datetime", "dbm", "decimal", "difflib", "dis", "distutils",
    "doctest", "email", "encodings", "ensurepip", "enum", "errno", "faulthandler", "fcntl",
    "filecmp", "fileinput", "fnmatch", "fractions", "ftplib", "functools", "gc", "genericpath",
    "getopt", "getpass", "gettext", "glob", "graphlib", "grp", "gzip", "hashlib", "heapq",
    "hmac", "html", "http", "idlelib", "imaplib", "imghdr", "imp", "importlib", "inspect",
    "io", "ipaddress", "itertools", "json", "keyword", "lib2to3", "linecache", "locale",
    "logging", "lzma", "mailbox", "mailcap", "marshal", "math", "mimetypes", "mmap",
    "modulefinder", "msilib", "msvcrt", "multiprocessing", "netrc", "nis", "nntplib", "nt",
    "ntpath", "nturl2path", "numbers", "opcode", "operator", "optparse", "os", "ossaudiodev",
    "pathlib", "pdb", "pickle", "pickletools", "pipes", "pkgutil", "platform", "plistlib",
    "poplib", "posix", "posixpath", "pprint", "profile", "profiling", "pstats", "pty", "pwd",
    "py_compile", "pyclbr", "pydoc", "pydoc_data", "pyexpat", "queue", "quopri", "random",
    "re", "readline", "reprlib", "resource", "rlcompleter", "runpy", "sched", "secrets",
    "select", "selectors", "shelve", "shlex", "shutil", "signal", "site", "smtpd", "smtplib",
    "sndhdr", "socket", "socketserver", "spwd", "sqlite3", "sre_compile", "sre_constants",
    "sre_parse", "ssl", "stat", "statistics", "string", "stringprep", "struct", "subprocess",
    "sunau", "symtable", "sys", "sysconfig", "syslog", "tabnanny", "tarfile", "telnetlib",
    "tempfile", "termios", "textwrap", "this", "threading", "time", "timeit", "tkinter",
    "token", "tokenize", "tomllib", "trace", "traceback", "tracemalloc", "tty", "turtle",
    "turtledemo", "types", "typing", "unicodedata", "unittest", "urllib", "uu", "uuid", "venv",
    "warnings", "wave", "weakref", "webbrowser", "winreg", "winsound", "wsgiref", "xdrlib",
    "xml", "xmlrpc", "zipapp", "zipfile", "zipimport", "zlib", "zoneinfo",
];

pub fn is_stdlib(module: &str) -> bool {
    STDLIB_MODULES.binary_search(&module).is_ok()
}

/// A top-level module in one of the assignment's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Module {
    /// As the archive has it: `tests/linked_list.py`, or `tests/linked_list/`
    /// for a package.
    path: String,
    package: bool,
}

/// The modules directly in `dir`, by name: its `.py` files, and its folders
/// with `.py` files directly in them. Dunder names and names Python can't
/// import are left out.
fn modules<'a>(dir: &str, paths: &[&'a str]) -> BTreeMap<&'a str, Module> {
    let mut found = BTreeMap::new();
    for path in paths {
        let Some(rest) = path.strip_prefix(dir).and_then(|r| r.strip_prefix('/')) else {
            continue;
        };
        let (name, package) = match rest.split_once('/') {
            None => match rest.strip_suffix(".py") {
                Some(stem) => (stem, false),
                None => continue,
            },
            Some((folder, inside)) if !inside.contains('/') && inside.ends_with(".py") => {
                (folder, true)
            }
            Some(_) => continue,
        };
        if !importable(name) || (name.starts_with("__") && name.ends_with("__")) {
            continue;
        }
        let path = if package {
            format!("{dir}/{name}/")
        } else {
            format!("{dir}/{name}.py")
        };
        // A module file shadows a same-named folder; either way, one per name.
        found
            .entry(name)
            .and_modify(|m: &mut Module| {
                if !package {
                    *m = Module {
                        path: path.clone(),
                        package,
                    };
                }
            })
            .or_insert(Module { path, package });
    }
    found
}

fn importable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// "a", "a and b", "a, b and c".
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// What a pytest assignment's upload should warn about its module names,
/// given every file path in the archive: a module in the tests named like one
/// of the student's (the starter's or the solution's), which the tests import
/// instead of the student's; and a student's module named like the standard
/// library's, which the tests may not get.
pub fn module_name_warnings(files: &AssignmentFiles, paths: &[&str]) -> Vec<String> {
    let student: Vec<BTreeMap<&str, Module>> = [&files.starter, &files.solution]
        .into_iter()
        .flatten()
        .map(|dir| modules(dir, paths))
        .collect();
    let theirs = |name: &str| -> Vec<String> {
        student
            .iter()
            .filter_map(|m| m.get(name).map(|m| format!("`{}`", m.path)))
            .collect()
    };
    let mut names: Vec<&str> = student.iter().flat_map(|m| m.keys().copied()).collect();
    names.sort_unstable();
    names.dedup();

    let mut warnings = Vec::new();
    if let Some(tests) = &files.tests {
        for (name, test) in modules(tests, paths) {
            let same = theirs(name);
            if same.is_empty() {
                continue;
            }
            warnings.push(format!(
                "`{}` has the same module name as {}: the tests will import `{}` instead of the \
                 student's `{name}`, so every student would be graded against that copy. Rename \
                 the one in `{tests}/`.",
                test.path,
                listed(&same),
                test.path,
            ));
        }
    }
    for name in names.into_iter().filter(|n| is_stdlib(n)) {
        let same = theirs(name);
        let package = student
            .iter()
            .find_map(|m| m.get(name))
            .is_some_and(|m| m.package);
        let instead = if package {
            format!("my_{name}/")
        } else {
            format!("my_{name}.py")
        };
        warnings.push(format!(
            "{} {} named like Python's standard `{name}` module: the tests may import Python's \
             `{name}` instead of the student's, depending on what was imported first. Rename the \
             module (e.g. to `{instead}`) and change the tests' imports to match.",
            listed(&same),
            if same.len() == 1 { "is" } else { "are" },
        ));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> AssignmentFiles {
        AssignmentFiles {
            starter: Some("starter".into()),
            tests: Some("tests".into()),
            solution: Some("solution".into()),
        }
    }

    #[test]
    fn the_list_is_sorted_for_lookup() {
        assert!(STDLIB_MODULES.windows(2).all(|w| w[0] < w[1]));
        assert!(is_stdlib("queue") && is_stdlib("cProfile") && is_stdlib("zoneinfo"));
        assert!(!is_stdlib("linked_list") && !is_stdlib("test") && !is_stdlib("_abc"));
    }

    #[test]
    fn a_test_file_named_like_the_students_module_is_said() {
        let paths = [
            "assignment.yml",
            "starter/linked_list.py",
            "solution/linked_list.py",
            "tests/linked_list.py",
            "tests/test_linked_list.py",
            "tests/conftest.py",
        ];
        assert_eq!(
            module_name_warnings(&files(), &paths),
            [
                "`tests/linked_list.py` has the same module name as `starter/linked_list.py` and \
                 `solution/linked_list.py`: the tests will import `tests/linked_list.py` instead \
                 of the student's `linked_list`, so every student would be graded against that \
                 copy. Rename the one in `tests/`."
            ]
        );
    }

    #[test]
    fn packages_count_and_deeper_or_other_files_do_not() {
        let paths = [
            "solution/graph/__init__.py",
            "solution/helpers/deep/util.py",
            "solution/data.txt",
            "solution/__init__.py",
            "tests/graph.py",
            "tests/helpers/fixtures.json",
            "tests/util.py",
            "tests/data.py",
            "tests/__init__.py",
        ];
        let said = module_name_warnings(&files(), &paths);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with("`tests/graph.py` has the same module name as `solution/graph/`:")
        );
    }

    #[test]
    fn a_student_module_named_like_the_standard_librarys_is_said() {
        let paths = [
            "starter/queue.py",
            "solution/queue.py",
            "solution/random/__init__.py",
            "starter/my-queue.py",
            "tests/test_queue.py",
        ];
        assert_eq!(
            module_name_warnings(&files(), &paths),
            [
                "`starter/queue.py` and `solution/queue.py` are named like Python's standard \
                 `queue` module: the tests may import Python's `queue` instead of the student's, \
                 depending on what was imported first. Rename the module (e.g. to \
                 `my_queue.py`) and change the tests' imports to match.",
                "`solution/random/` is named like Python's standard `random` module: the tests \
                 may import Python's `random` instead of the student's, depending on what was \
                 imported first. Rename the module (e.g. to `my_random/`) and change the tests' \
                 imports to match.",
            ]
        );
    }

    #[test]
    fn folders_are_where_the_assignment_says() {
        let files = AssignmentFiles {
            starter: Some("src/given".into()),
            tests: Some("grading".into()),
            solution: None,
        };
        let paths = ["src/given/stack.py", "grading/stack.py", "tests/stack.py"];
        let said = module_name_warnings(&files, &paths);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0]
                .starts_with("`grading/stack.py` has the same module name as `src/given/stack.py`")
        );
        assert!(said[0].ends_with("Rename the one in `grading/`."));
        assert!(
            module_name_warnings(&AssignmentFiles::default(), &paths).is_empty(),
            "no folders, nothing to say"
        );
    }
}
