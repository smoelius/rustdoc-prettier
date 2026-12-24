//! # rustdoc-prettier
//!
//! Format `//!` and `///` comments with prettier

use anyhow::{Context, Result, anyhow, bail, ensure};
use elaborate::std::{
    env::{current_dir_wc, var_wc},
    fs::read_to_string_wc,
    io::WriteContext,
    path::PathContext,
    process::{ChildContext, CommandContext, ExitStatusContext},
    thread::available_parallelism_wc,
};
use glob::{GlobError, MatchOptions, glob_with};
use itertools::Itertools;
use methodify::methodify;
use rewriter::{Backup, LineColumn, Rewriter, Span};
use std::{
    cmp::max,
    collections::HashSet,
    env,
    fs::{read_to_string, write},
    io,
    ops::Range,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        LazyLock,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

mod parallelism;
use parallelism::{
    DecrementUsedParallelism, cancel, cancelled, reserve_slot, run_or_cancel, take_error,
};

mod resolve_project_file;
use resolve_project_file::resolve_project_file;

const PRETTIER_PROGRAM: &str = if cfg!(windows) {
    "prettier.cmd"
} else {
    "prettier"
};

const NPX_PROGRAM: &str = if cfg!(windows) { "npx.cmd" } else { "npx" };

#[rustfmt::skip]
const HELP: &str = "\
Usage: rustdoc-prettier [ARGS]

Arguments ending with `.rs` are considered source files and are
formatted. All other arguments are forwarded to `prettier`, with
one exception. An option of the form:

    ---max-width <N>

is converted to options of the form:

    --prose-wrap always --print-width <M>

where `M` is `N` minus the sum of the widths of the indentation,
the `//!` or `///` syntax, and the space that might follow that
syntax. If a rustfmt.toml file is found in a current or parent
directory, and the file has a `max_width` or `comment_width`
key, the `--max-width` option is applied automatically.

rustdoc-prettier supports glob patterns. Example:

    rustdoc-prettier '**/*.rs'

References

- https://prettier.io/docs/en/options.html
- https://rust-lang.github.io/rustfmt/?version=main&search=
";

#[derive(Clone, Default)]
struct Options {
    /// Preferred maximum width of a formatted line
    max_width: Option<usize>,
    /// Source files to format
    patterns: Vec<String>,
    /// Whether `args` includes `--check` and thus files should not be overwritten
    check: bool,
    /// Arguments to pass to `prettier`
    args: Vec<String>,
}

#[derive(Debug)]
struct Chunk {
    lines: Range<usize>,
    characteristics: Characteristics,
    span: Span,
    docs: String,
}

/// Describes doc comments that need formatting
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Characteristics {
    indent: usize,
    kind: DocKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DocKind {
    Inner,
    Outer,
}

static N_THREADS: LazyLock<usize> = LazyLock::new(|| {
    max(
        1,
        available_parallelism_wc().unwrap().get().saturating_sub(1),
    )
});

fn main() -> Result<()> {
    ctrlc::set_handler(|| cancel(anyhow!("Ctrl-C detected")))?;
    let Some(mut opts) = process_args()? else {
        return Ok(());
    };
    if opts.max_width.is_none() {
        opts.max_width = rustfmt_max_width()?;
    }

    // smoelius: Check that `prettier` or `npx` is installed.
    let _: Command = prettier_command()?;

    // Join file workers and spawners before committing or restoring backups.
    let mut backups = Vec::new();
    thread::scope(|scope| run_or_cancel(|| format_files(scope, opts, &mut backups)));
    if let Some(error) = take_error() {
        return Err(error);
    }
    for mut backup in backups {
        let _: Option<()> = backup
            .disable()
            .treat_deleted_path_error_as_not_found_on_windows(backup.path())
            .ignore_not_found(|| String::from("failed while disabling backup"))?;
    }
    Ok(())
}

fn process_args() -> Result<Option<Options>> {
    let mut opts = Options::default();
    let mut iter = env::args().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--help" || arg == "-h" {
            println!("{HELP}");
            return Ok(None);
        } else if arg == "--max-width" {
            let Some(arg) = iter.next() else {
                bail!("missing argument to --max--width");
            };
            let width = arg.parse()?;
            opts.max_width = Some(width);
        } else if let Some(arg) = arg.strip_prefix("--max-width=") {
            let width = arg.parse()?;
            opts.max_width = Some(width);
        } else if arg == "--version" || arg == "-V" {
            version();
            return Ok(None);
        } else if arg.to_lowercase().ends_with(".rs") {
            opts.patterns.push(arg);
        } else {
            if arg == "--check" {
                opts.check = true;
            }
            opts.args.push(arg);
        }
    }
    Ok(Some(opts))
}

fn version() {
    const RUSTDOC_PRETTIER_VERSION: &str = env!("CARGO_PKG_VERSION");
    let using = if let Some(prettier_version) = &*PRETTIER_VERSION {
        format!("using prettier {prettier_version}")
    } else if let Some(npx_version) = &*NPX_VERSION {
        format!("using npx {npx_version}")
    } else {
        String::from("neither prettier nor npx is installed")
    };
    println!("rustdoc-prettier {RUSTDOC_PRETTIER_VERSION} ({using})");
}

fn rustfmt_max_width() -> Result<Option<usize>> {
    let current_dir = current_dir_wc()?;
    let Some(path) =
        resolve_project_file(&current_dir).with_context(|| "failed to find `rustfmt.toml` file")?
    else {
        return Ok(None);
    };
    let contents = read_to_string_wc(path)?;
    let table = contents.parse::<toml::Table>()?;
    if let Some(max_width) = table.get("max_width") {
        let Some(max_width_i64) = max_width.as_integer() else {
            bail!("`max_width` is not an integer");
        };
        let max_width = usize::try_from(max_width_i64)?;
        return Ok(Some(max_width));
    }
    if let Some(comment_width) = table.get("comment_width") {
        let Some(comment_width_i64) = comment_width.as_integer() else {
            bail!("`comment_width` is not an integer");
        };
        let mut comment_width = usize::try_from(comment_width_i64)?;
        // smoelius: Work around `comment_width` off-by-one error in `rustfmt`:
        // https://github.com/rust-lang/rustfmt/issues/6180
        if enabled("WORK_AROUND_COMMENT_WIDTH_OFF_BY_ONE") {
            comment_width = comment_width.saturating_sub(1);
        }
        return Ok(Some(comment_width));
    }
    Ok(None)
}

fn format_files<'scope>(
    scope: &'scope thread::Scope<'scope, '_>,
    mut opts: Options,
    backups: &mut Vec<Backup>,
) -> Result<()> {
    // Overlapping patterns can match the same file. Schedule each file only once to avoid
    // sharing violations on Windows.
    let mut scheduled_paths = HashSet::new();
    // smoelius: Split off `opts.patterns` so that its contents are not cloned before each call to
    // `scope.spawn`.
    for pattern in opts.patterns.split_off(0) {
        if cancelled() {
            break;
        }
        let mut found = false;
        let match_options = MatchOptions {
            require_literal_leading_dot: true,
            ..MatchOptions::new()
        };
        for result in glob_with(&pattern, match_options)? {
            if cancelled() {
                return Ok(());
            }
            let Some(path) = result
                .or_else(|error| {
                    let path_buf = error.path().to_path_buf();
                    Err(GlobError::into(error))
                        .treat_deleted_path_error_as_not_found_on_windows(&path_buf)
                })
                .ignore_not_found(|| format!("failed while reading `{pattern}`"))?
            else {
                continue;
            };
            if scheduled_paths.contains(&path) {
                found = true;
                continue;
            }
            let Some(backup) = Backup::new(&path)
                .treat_einval_as_not_found_on_macos(&path)
                .treat_deleted_path_error_as_not_found_on_windows(&path)
                .ignore_not_found(|| format!("failed while backing up `{}`", path.display()))?
            else {
                continue;
            };
            scheduled_paths.insert(path.clone());
            backups.push(backup);
            let opts = opts.clone();
            scope.spawn(move || run_or_cancel(|| format_file(scope, opts, path)));
            found = true;
        }
        ensure!(found, "found no files matching pattern: {pattern}");
    }

    Ok(())
}

fn format_file<'scope>(
    scope: &'scope thread::Scope<'scope, '_>,
    opts: Options,
    path: impl AsRef<Path>,
) -> Result<()> {
    let check = opts.check;
    #[allow(clippy::disallowed_methods)]
    let Some(contents) = read_to_string(&path)
        .treat_deleted_path_error_as_not_found_on_windows(path.as_ref())
        .ignore_not_found(|| format!("failed while reading `{}`", path.as_ref().display()))?
    else {
        return Ok(());
    };

    let chunks = chunk(&contents);
    let characteristics = chunks
        .iter()
        .map(|chunk| chunk.characteristics)
        .collect::<Vec<_>>();

    let (sender, receiver) = sync_channel::<Prettier>(*N_THREADS);
    // Record a spawn failure before dropping the sender and waking the receiver.
    scope.spawn(move || run_or_cancel(|| prettier_spawner(&opts, &characteristics, &sender)));

    let mut rewriter = Rewriter::new(&contents);

    for chunk in chunks {
        if cancelled() {
            return Ok(());
        }

        let Some(docs) = format_chunk(&receiver, &chunk, path.as_ref()) else {
            return Ok(());
        };

        rewriter.rewrite(&chunk.span, &docs)?;
    }

    let contents = rewriter.contents();

    if !check && !cancelled() {
        #[allow(clippy::disallowed_methods)]
        write(&path, contents)
            .treat_einval_as_not_found_on_macos(path.as_ref())
            .treat_deleted_path_error_as_not_found_on_windows(path.as_ref())
            .ignore_not_found(|| format!("failed while writing `{}`", path.as_ref().display()))?;
    }

    Ok(())
}

/// Warns about and converts a macOS `EINVAL` error into an [`io::ErrorKind::NotFound`] error if
/// `path` disappeared while the operation was in progress.
///
/// Creating a file in a directory that is concurrently removed fails with `ENOENT` on Linux, but
/// can fail with `EINVAL` on macOS.
#[methodify]
fn treat_einval_as_not_found_on_macos<T>(result: io::Result<T>, path: &Path) -> io::Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            // `tempfile` wraps the underlying error in a type that reports neither its
            // `raw_os_error` nor it as a `source`. But the error's kind is preserved, and `EINVAL`
            // maps to `InvalidInput`.
            if cfg!(target_os = "macos")
                && error.kind() == io::ErrorKind::InvalidInput
                && matches!(path.try_exists_wc(), Ok(false))
            {
                eprintln!("Warning: treating {error} as not found");
                Err(io::Error::new(io::ErrorKind::NotFound, error))
            } else {
                Err(error)
            }
        }
    }
}

/// On Windows, converts an error into [`io::ErrorKind::NotFound`] if `path` disappeared while the
/// operation was in progress.
#[methodify]
fn treat_deleted_path_error_as_not_found_on_windows<T>(
    result: io::Result<T>,
    path: &Path,
) -> io::Result<T> {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    #[allow(clippy::disallowed_methods)]
    match result {
        Err(error)
            if cfg!(windows)
                && (error.kind() == io::ErrorKind::PermissionDenied
                    || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
                && let Ok((false, n_retries)) = path.try_exists_with_retries() =>
        {
            eprintln!("Warning: treating {error} (with {n_retries} retries) as not found");
            Err(io::Error::new(io::ErrorKind::NotFound, error))
        }
        result => result,
    }
}

#[methodify]
fn try_exists_with_retries(path: &Path) -> io::Result<(bool, usize)> {
    const DURATION_MAX: Duration = Duration::from_millis(100);
    let instant = Instant::now();
    let mut duration_curr = Duration::from_millis(1);
    let mut n_retries = 0;
    loop {
        #[allow(clippy::disallowed_methods)]
        let result = path.try_exists();
        match &result {
            Ok(false) => return Ok((false, n_retries)),
            Ok(true) => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
            Err(_) => return result.map(|exists| (exists, n_retries)),
        }
        let duration_remaining = DURATION_MAX.saturating_sub(instant.elapsed());
        if duration_remaining.is_zero() {
            return result.map(|exists| (exists, n_retries));
        }
        thread::sleep(duration_curr.min(duration_remaining));
        duration_curr = duration_curr.saturating_mul(2);
        n_retries += 1;
    }
}

#[methodify]
fn ignore_not_found<T>(
    result: io::Result<T>,
    context: impl FnOnce() -> String,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            let context = context();
            if error.kind() == io::ErrorKind::NotFound {
                eprintln!("Warning: {context}: {error}");
                Ok(None)
            } else {
                Err(error).context(context)
            }
        }
    }
}

fn chunk(contents: &str) -> Vec<Chunk> {
    let mut line_curr = 1;
    let mut chunks = Vec::new();
    for (key, preprocessed_lines) in &contents
        .split_inclusive('\n')
        .map(preprocess_line)
        .chunk_by(PreprocessedLine::characteristics)
    {
        let preprocessed_lines = preprocessed_lines.collect::<Vec<_>>();
        let line_prev = line_curr;
        line_curr += preprocessed_lines.len();
        if let Some(characteristics) = key {
            let start = LineColumn {
                line: line_prev,
                column: 0,
            };
            let end = last_valid_line_column(line_prev, &preprocessed_lines);
            chunks.push(Chunk {
                lines: line_prev..line_curr,
                characteristics,
                span: Span::new(start, end),
                docs: preprocessed_lines
                    .iter()
                    .map(PreprocessedLine::suffix)
                    .collect(),
            });
        }
    }
    chunks
}

#[derive(Clone, Copy, Default)]
struct PreprocessedLine<'a> {
    characteristics: Option<Characteristics>,
    prefix_chars: usize,
    suffix: &'a str,
}

impl PreprocessedLine<'_> {
    fn characteristics(&self) -> Option<Characteristics> {
        self.characteristics
    }

    fn suffix(&self) -> &str {
        self.suffix
    }
}

fn preprocess_line(line: &str) -> PreprocessedLine<'_> {
    let indent = line.chars().take_while(char::is_ascii_whitespace).count();
    let unindented = &line[indent..];
    let (characteristics, suffix) = if let Some(suffix) = unindented.strip_prefix("//!") {
        (
            Characteristics {
                indent,
                kind: DocKind::Inner,
            },
            suffix,
        )
    } else if let Some(suffix) = unindented.strip_prefix("///") {
        (
            Characteristics {
                indent,
                kind: DocKind::Outer,
            },
            suffix,
        )
    } else {
        return PreprocessedLine::default();
    };

    // smoelius: Skip at most one non-newline whitespace character after the `//!` or `///`.
    let after_space = match suffix {
        "\n" | "\r\n" => None,
        _ => suffix.strip_prefix(char::is_whitespace),
    };

    PreprocessedLine {
        characteristics: Some(characteristics),
        prefix_chars: line.len() - suffix.len() + usize::from(after_space.is_some()),
        suffix: after_space.unwrap_or(suffix),
    }
}

fn last_valid_line_column(start: usize, preprocessed_lines: &[PreprocessedLine]) -> LineColumn {
    let last_line = preprocessed_lines
        .last()
        .expect("chunk should have at least one line");
    if last_line.suffix.ends_with('\n') {
        LineColumn {
            line: start + preprocessed_lines.len(),
            column: 0,
        }
    } else {
        LineColumn {
            line: start + preprocessed_lines.len() - 1,
            column: last_line.prefix_chars + last_line.suffix.chars().count(),
        }
    }
}

struct Prettier {
    child: Child,
    decrement_used_parallelism: DecrementUsedParallelism,
}

/// Spawns a `prettier` instance for each element of `characteristics`, and sends the instance over
/// `sender`
///
/// Note that `characteristics` influences the arguments passed to `prettier`. So the `prettier`
/// instances must be consumed in the same order in which they were spawned.
fn prettier_spawner(
    opts: &Options,
    characteristics: &[Characteristics],
    sender: &SyncSender<Prettier>,
) -> Result<()> {
    for &characteristics in characteristics {
        let Some(slot) = reserve_slot() else {
            break;
        };
        let mut command = prettier_command()?;
        command.arg("--parser=markdown");
        if let Some(max_width) = opts.max_width {
            command.arg("--prose-wrap=always");
            command.arg(format!(
                "--print-width={}",
                max_width.saturating_sub(characteristics.indent + 4)
            ));
        }
        command.args(&opts.args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = match command.spawn_wc().context("failed to spawn `prettier`") {
            Ok(child) => child,
            Err(error) => {
                // Cancel before releasing the slot to another spawner.
                cancel(error);
                break;
            }
        };
        let prettier = Prettier {
            child,
            decrement_used_parallelism: slot,
        };
        // The channel holds N_THREADS children. A failed send means the worker has
        // already stopped. Let it report the original error.
        if sender.try_send(prettier).is_err() {
            break;
        }
    }
    Ok(())
}

fn format_chunk(receiver: &Receiver<Prettier>, chunk: &Chunk, path: &Path) -> Option<String> {
    // Keep the slot until any formatting error has been recorded. Otherwise a
    // waiting spawner can start another child before it sees cancellation.
    let Prettier {
        mut child,
        decrement_used_parallelism: _slot,
    } = receiver.recv().ok()?;
    let result = (|| -> Result<String> {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("child has no stdin"))?;
        stdin.write_all_wc(chunk.docs.as_bytes())?;
        drop(stdin);
        let output = child.wait_with_output_wc()?;
        ensure!(
            output.status.success(),
            "`prettier` exited {}",
            exit_status_adverbial(output.status)
        );
        Ok(String::from_utf8(output.stdout)?)
    })();
    match result {
        Ok(docs) => Some(postprocess_docs(chunk.characteristics, &docs)),
        Err(error) => {
            cancel(error.context(format!(
                "failed to format {}:{:?}",
                path.display(),
                chunk.lines
            )));
            None
        }
    }
}

fn prettier_command() -> Result<Command> {
    if PRETTIER_VERSION.is_some() {
        Ok(Command::new(PRETTIER_PROGRAM))
    } else if NPX_VERSION.is_some() {
        let mut command = Command::new(NPX_PROGRAM);
        command.arg("prettier");
        Ok(command)
    } else {
        bail!("neither prettier nor npx is installed")
    }
}

static PRETTIER_VERSION: LazyLock<Option<String>> =
    LazyLock::new(|| program_version(PRETTIER_PROGRAM).ok());

static NPX_VERSION: LazyLock<Option<String>> = LazyLock::new(|| program_version(NPX_PROGRAM).ok());

fn program_version(program: &str) -> Result<String> {
    let output = Command::new(program).arg("--version").output_wc()?;
    if !output.status.success() {
        bail!(
            "`{program} --version` exited {}",
            exit_status_adverbial(output.status)
        );
    }
    str::from_utf8(output.stdout.trim_ascii_end())
        .map(ToOwned::to_owned)
        .map_err(Into::into)
}

fn exit_status_adverbial(status: ExitStatus) -> String {
    status
        .code_wc()
        .map(|code| format!("with code {code}"))
        .unwrap_or(String::from("abnormally"))
}

fn postprocess_docs(characteristics: Characteristics, docs: &str) -> String {
    let Characteristics { indent, kind, .. } = characteristics;
    let line_ending = if docs.ends_with("\r\n") { "\r\n" } else { "\n" };
    docs.lines()
        .map(|line| {
            format!(
                "{:indent$}{}{}{}{line_ending}",
                "",
                match kind {
                    DocKind::Inner => "//!",
                    DocKind::Outer => "///",
                },
                if line.is_empty() { "" } else { " " },
                line,
            )
        })
        .collect()
}

fn enabled(key: &str) -> bool {
    var_wc(key).is_ok_and(|value| value != "0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use parallelism::used_parallelism;
    use std::sync::Mutex;

    #[test]
    fn readme_contains_help() {
        let readme = read_to_string_wc("README.md").unwrap();
        // smoelius: Skip the first two lines, which give the usage.
        let help = HELP.split_inclusive('\n').skip(2).collect::<String>();
        assert!(readme.contains(&help));
    }

    // Serialize tests that share the global parallelism counter and cancellation state.
    static USED_PARALLELISM_TEST_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn cancellation_wakes_spawners_and_preserves_the_first_error() {
        let _guard = USED_PARALLELISM_TEST_MUTEX.lock().unwrap();
        let slots = (0..*N_THREADS)
            .map(|_| reserve_slot().unwrap())
            .collect::<Vec<_>>();
        thread::scope(|scope| {
            let (sender, receiver) = sync_channel(1);
            scope.spawn(move || sender.send(reserve_slot().is_none()).unwrap());
            run_or_cancel(|| bail!("formatting failed"));
            // Release the slots on timeout so the scope can still join the waiter.
            let result = receiver.recv_timeout(Duration::from_secs(5));
            drop(slots);
            assert!(result.unwrap());
            scope.spawn(|| run_or_cancel(|| panic!("later panic")));
        });
        assert_eq!(0, used_parallelism());
        assert_eq!("formatting failed", take_error().unwrap().to_string());
    }

    #[test]
    fn failed_spawn_releases_reserved_slot() {
        let _guard = USED_PARALLELISM_TEST_MUTEX.lock().unwrap();
        // An embedded NUL makes the OS command invalid on every platform.
        let opts = Options {
            args: vec![String::from("\0")],
            ..Options::default()
        };
        let chunk = chunk("/// Example\n").remove(0);
        let (sender, _receiver) = sync_channel(1);
        prettier_spawner(&opts, &[chunk.characteristics], &sender).unwrap();
        assert_eq!(
            "failed to spawn `prettier`",
            take_error().unwrap().to_string()
        );
        assert_eq!(0, used_parallelism());
    }

    #[test]
    fn used_parallelism_is_decremented_when_format_chunk_fails() {
        let _guard = USED_PARALLELISM_TEST_MUTEX.lock().unwrap();
        assert_eq!(0, used_parallelism());

        let chunk = chunk("///  Needs formatting\n").remove(0);
        let receiver = spawn_prettier_instance(&chunk);

        assert!(format_chunk(&receiver, &chunk, Path::new("example.rs")).is_none());
        assert!(take_error().is_some());
        assert_eq!(0, used_parallelism());
    }

    #[test]
    fn used_parallelism_is_decremented_when_queued_prettier_is_dropped() {
        let _guard = USED_PARALLELISM_TEST_MUTEX.lock().unwrap();
        assert_eq!(0, used_parallelism());

        let chunk = chunk("///  Needs formatting\n").remove(0);
        let receiver = spawn_prettier_instance(&chunk);

        // Dropping a queued child must release its slot.
        drop(receiver);
        assert_eq!(0, used_parallelism());
    }

    /// Spawns a `prettier` instance to check `chunk` and returns a [`Receiver`] from which it can
    /// be retrieved.
    fn spawn_prettier_instance(chunk: &Chunk) -> Receiver<Prettier> {
        let opts = Options {
            args: vec![String::from("--check")],
            ..Options::default()
        };
        let (sender, receiver) = sync_channel(1);
        prettier_spawner(&opts, &[chunk.characteristics], &sender).unwrap();
        assert_eq!(1, used_parallelism());
        receiver
    }

    #[cfg(windows)]
    #[test]
    fn try_exists_with_retries_retries_delete_pending_file() {
        use elaborate::std::fs::{OpenOptionsContext, write_wc};
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};

        const DELETE: u32 = 0x0001_0000;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_WRITE: u32 = 0x0000_0002;
        const FILE_SHARE_DELETE: u32 = 0x0000_0004;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        const DELETE_PENDING_DURATION: Duration = Duration::from_millis(50);

        let tempdir = tempfile::tempdir().unwrap();
        let path_buf = tempdir.path().join("delete-pending");
        write_wc(&path_buf, "").unwrap();
        let file = OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open_wc(&path_buf)
            .unwrap();

        let (sender, receiver) = sync_channel(0);
        let handle = thread::spawn(move || {
            sender.send(()).unwrap();
            thread::sleep(DELETE_PENDING_DURATION);
            drop(file);
        });
        receiver.recv().unwrap();

        let (exists, n_retries) = try_exists_with_retries(&path_buf).unwrap();

        handle.join().unwrap();

        assert!(!exists);
        assert!(0 < n_retries);
    }
}
