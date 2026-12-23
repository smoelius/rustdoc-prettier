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
    convert::identity,
    env,
    fs::{read_to_string, write},
    io,
    ops::Range,
    path::Path,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Condvar, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{Scope, ScopedJoinHandle, scope, sleep},
    time::{Duration, Instant},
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

static CTRLC: AtomicBool = AtomicBool::new(false);

fn main() -> Result<()> {
    ctrlc::set_handler(|| CTRLC.store(true, Ordering::SeqCst))?;
    let Some(mut opts) = process_args()? else {
        return Ok(());
    };
    if opts.max_width.is_none() {
        opts.max_width = rustfmt_max_width()?;
    }

    // smoelius: Check that `prettier` or `npx` is installed.
    let _: Command = prettier_command()?;

    // Join file workers, spawners and discarded children before committing or restoring backups.
    let mut backups = Vec::new();
    scope(|scope| format_files(scope, opts, &mut backups))?;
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
    scope: &'scope Scope<'scope, '_>,
    mut opts: Options,
    backups: &mut Vec<Backup>,
) -> Result<()> {
    // Overlapping patterns can match the same file. Schedule each file only once to avoid
    // sharing violations on Windows.
    let mut scheduled_paths = HashSet::new();
    let mut handles = Vec::new();
    // smoelius: Split off `opts.patterns` so that its contents are not cloned before each call to
    // `scope.spawn`.
    for pattern in opts.patterns.split_off(0) {
        let mut found = false;
        let match_options = MatchOptions {
            require_literal_leading_dot: true,
            ..MatchOptions::new()
        };
        for result in glob_with(&pattern, match_options)? {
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
            handles.push(scope.spawn(move || format_file(scope, opts, path)));
            found = true;
        }
        ensure!(found, "found no files matching pattern: {pattern}");
    }

    for handle in handles {
        join_anyhow(handle)?;
    }
    Ok(())
}

fn format_file<'scope>(
    scope: &'scope Scope<'scope, '_>,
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
    let handle = scope.spawn(move || prettier_spawner(scope, &opts, &characteristics, &sender));

    let mut rewriter = Rewriter::new(&contents);

    for chunk in chunks {
        if CTRLC.load(Ordering::SeqCst) {
            bail!("Ctrl-C detected");
        }

        let docs = format_chunk(&receiver, &chunk).with_context(|| {
            format!(
                "failed to format {}:{:?}",
                path.as_ref().display(),
                chunk.lines
            )
        })?;

        rewriter.rewrite(&chunk.span, &docs)?;
    }

    let contents = rewriter.contents();

    if !check {
        #[allow(clippy::disallowed_methods)]
        write(&path, contents)
            .treat_einval_as_not_found_on_macos(path.as_ref())
            .treat_deleted_path_error_as_not_found_on_windows(path.as_ref())
            .ignore_not_found(|| format!("failed while writing `{}`", path.as_ref().display()))?;
    }

    join_anyhow(handle)?;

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
        sleep(duration_curr.min(duration_remaining));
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

struct Prettier<'scope, 'env> {
    scope: &'scope Scope<'scope, 'env>,
    child: Option<(Child, DecrementUsedParallelism)>,
}

impl Drop for Prettier<'_, '_> {
    fn drop(&mut self) {
        if let Some((child, slot)) = self.child.take() {
            // A discarded npx process may still be installing Prettier. Close stdin and drain both
            // output pipes so it can release its cache lock before we free the slot.
            self.scope.spawn(move || {
                let _ = child.wait_with_output_wc();
                drop(slot);
            });
        }
    }
}

/// Spawns a `prettier` instance for each element of `characteristics`, and sends the instance over
/// `sender`
///
/// Note that `characteristics` influences the arguments passed to `prettier`. So the `prettier`
/// instances must be consumed in the same order in which they were spawned.
#[allow(clippy::unnecessary_wraps)]
fn prettier_spawner<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    opts: &Options,
    characteristics: &[Characteristics],
    sender: &SyncSender<Prettier<'scope, 'env>>,
) -> Result<()> {
    for &characteristics in characteristics {
        let mut used_parallelism = lock_used_parallelism_for_incrementing();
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
        let child = command.spawn_wc().expect("failed to spawn `prettier`");
        // smoelius: The `sender` channel is created with a capacity of `N_THREADS`, and no more
        // than `N_THREADS` children exist at any time. For these reasons, the next `try_send`
        // should fail only if prettier exits. In that case, we should unwind gracefully so that an
        // error message returned elsewhere can be displayed to the user.
        *used_parallelism += 1;
        let prettier = Prettier {
            scope,
            child: Some((child, DecrementUsedParallelism)),
        };
        drop(used_parallelism);
        sender
            .try_send(prettier)
            .map_err(|error| anyhow!("failed to send `prettier`: {error}"))?;
    }
    Ok(())
}

fn format_chunk(receiver: &Receiver<Prettier>, chunk: &Chunk) -> Result<String> {
    let docs = receiver.recv()?.format(&chunk.docs)?;

    Ok(postprocess_docs(chunk.characteristics, &docs))
}

impl Prettier<'_, '_> {
    fn format(mut self, docs: &str) -> Result<String> {
        self.take_stdin()?.write_all_wc(docs.as_bytes())?;

        let (child, slot) = self.child.take().unwrap();
        let output = child.wait_with_output_wc()?;
        ensure!(
            output.status.success(),
            "`prettier` exited {}",
            exit_status_adverbial(output.status)
        );

        drop(slot);

        Ok(String::from_utf8(output.stdout)?)
    }

    fn take_stdin(&mut self) -> Result<ChildStdin> {
        let (child, _) = self.child.as_mut().unwrap();
        child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("child has no stdin"))
    }
}

static USED_PARALLELISM: Mutex<usize> = Mutex::new(0);
static USED_PARALLELISM_CONDVAR: Condvar = Condvar::new();

fn lock_used_parallelism_for_incrementing() -> MutexGuard<'static, usize> {
    let used_parallelism = USED_PARALLELISM.lock().unwrap();
    USED_PARALLELISM_CONDVAR
        .wait_while(used_parallelism, |used_parallelism| {
            *used_parallelism >= *N_THREADS
        })
        .unwrap()
}

struct DecrementUsedParallelism;

impl Drop for DecrementUsedParallelism {
    fn drop(&mut self) {
        decrement_used_parallelism();
    }
}

fn decrement_used_parallelism() {
    let mut used_parallelism = USED_PARALLELISM.lock().unwrap();
    *used_parallelism -= 1;
    USED_PARALLELISM_CONDVAR.notify_one();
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

fn join_anyhow<T>(handle: ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    handle
        .join()
        .map_err(|error| anyhow!("{error:?}"))
        .and_then(identity)
}

fn enabled(key: &str) -> bool {
    var_wc(key).is_ok_and(|value| value != "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readme_contains_help() {
        let readme = read_to_string_wc("README.md").unwrap();
        // smoelius: Skip the first two lines, which give the usage.
        let help = HELP.split_inclusive('\n').skip(2).collect::<String>();
        assert!(readme.contains(&help));
    }

    // smoelius: `used_parallelism_is_decremented_when_format_chunk_fails` and
    // `used_parallelism_is_decremented_when_queued_prettier_is_dropped` both use
    // `USED_PARALLELISM`. Ensure the two tests do not interfere with each other.
    static USED_PARALLELISM_TEST_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn used_parallelism_is_decremented_when_format_chunk_fails() {
        let _guard = USED_PARALLELISM_TEST_MUTEX.lock().unwrap();
        assert_eq!(*USED_PARALLELISM.lock().unwrap(), 0);

        let chunk = chunk("///  Needs formatting\n").remove(0);
        scope(|scope| {
            let receiver = spawn_prettier_instance(scope, &chunk);
            assert!(format_chunk(&receiver, &chunk).is_err());
            assert_eq!(*USED_PARALLELISM.lock().unwrap(), 0);
        });
    }

    #[test]
    fn used_parallelism_is_decremented_when_queued_prettier_is_dropped() {
        let _guard = USED_PARALLELISM_TEST_MUTEX.lock().unwrap();
        assert_eq!(*USED_PARALLELISM.lock().unwrap(), 0);

        let chunk = chunk("///  Needs formatting\n").remove(0);
        scope(|scope| {
            let mut prettier = spawn_prettier_instance(scope, &chunk).recv().unwrap();
            // Keep stdin open so Prettier cannot finish before we check the counter.
            let stdin = prettier.take_stdin().unwrap();
            let (sender, receiver) = sync_channel(1);
            sender.send(prettier).unwrap();
            drop(sender);
            drop(receiver);
            assert_eq!(*USED_PARALLELISM.lock().unwrap(), 1);
            drop(stdin);
        });
        assert_eq!(*USED_PARALLELISM.lock().unwrap(), 0);
    }

    /// Spawns a `prettier` instance to check `chunk` and returns a [`Receiver`] from which it can
    /// be retrieved.
    fn spawn_prettier_instance<'scope, 'env>(
        scope: &'scope Scope<'scope, 'env>,
        chunk: &Chunk,
    ) -> Receiver<Prettier<'scope, 'env>> {
        let opts = Options {
            args: vec![String::from("--check")],
            ..Options::default()
        };
        let (sender, receiver) = sync_channel(1);
        prettier_spawner(scope, &opts, &[chunk.characteristics], &sender).unwrap();
        assert_eq!(*USED_PARALLELISM.lock().unwrap(), 1);
        receiver
    }

    #[cfg(windows)]
    #[test]
    fn try_exists_with_retries_retries_delete_pending_file() {
        use elaborate::std::fs::{OpenOptionsContext, write_wc};
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt, thread::spawn};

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
        let handle = spawn(move || {
            sender.send(()).unwrap();
            sleep(DELETE_PENDING_DURATION);
            drop(file);
        });
        receiver.recv().unwrap();

        let (exists, n_retries) = try_exists_with_retries(&path_buf).unwrap();

        handle.join().unwrap();

        assert!(!exists);
        assert!(0 < n_retries);
    }
}
