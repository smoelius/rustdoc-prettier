# Changelog

## 3.1.0

- FEATURE: Use `npx` if `prettier` is not installed ([8f0f503](https://github.com/smoelius/rustdoc-prettier/commit/8f0f50327fc79bd1b481b653fed7400d08b524b7))

## 3.0.1

- Add semantic versioning policy to README.md ([0fd3f12](https://github.com/smoelius/rustdoc-prettier/commit/0fd3f12aaa65d740552f72d5a1b6409342bb76b1))
- Handle doc comments without a trailing newline ([074c387](https://github.com/smoelius/rustdoc-prettier/commit/074c387f7b746b8f414ab83791df3644cab167f6))
- Preserve Prettier's CRLF line endings in doc comments ([de77024](https://github.com/smoelius/rustdoc-prettier/commit/de770248509960af79c25e665a8962ce53cab0d5))
- Dependency updates
  - `rewriter` upgraded to version 3

## 3.0.0

- BREAKING: Gate `comment_width` off-by-one workaround behind `WORK_AROUND_COMMENT_WIDTH_OFF_BY_ONE` environment variable rather than apply the workaround by default ([65e254f](https://github.com/smoelius/rustdoc-prettier/commit/65e254f895fafb6a0399a6623a0d0a9fa3bc2ae7))

## 2.1.0

- Improve error messages ([341428a](https://github.com/smoelius/rustdoc-prettier/commit/341428a63586001b3a011c6c0a309fcaf61df3a4) and [61953a9](https://github.com/smoelius/rustdoc-prettier/commit/61953a9af2009fa6b30469eef8b606818babdae9))
- FEATURE: `rustdoc-prettier --version` now includes `node` version and `prettier` version ([35da1ef](https://github.com/smoelius/rustdoc-prettier/commit/35da1ef154694579d6bbdff1621878af0929e05c))
- Work around off-by-one error in `rustfmt` `comment_width` implementation ([9751ef0](https://github.com/smoelius/rustdoc-prettier/commit/9751ef031615ec1725e6d37bcf16bb155e57d147))
- Improve "No such file or directory" error tolerance on macOS ([a2ce6a7](https://github.com/smoelius/rustdoc-prettier/commit/a2ce6a76f226ec9ee966bf3163dff95f545c3f9c))
- Avoid formatting the same file multiple times ([b61ae41](https://github.com/smoelius/rustdoc-prettier/commit/b61ae4199f0cbb3570ff5d1c93453af2aa87392d))
- Improve "No such file or directory" error tolerance on Windows ([dfbd77a](https://github.com/smoelius/rustdoc-prettier/commit/dfbd77aae6fbce0deebb7411925f9e5671e691a3) and [79bdb94](https://github.com/smoelius/rustdoc-prettier/commit/79bdb9467c8a6dd0f693ab981a823aaf994f8449))
- Dependency updates
  - `rewriter` upgraded to version 2.1

## 2.0.0

- Emit more informative error messages ([8222a7c](https://github.com/smoelius/rustdoc-prettier/commit/8222a7c99ff385bd4f41a3738b255986657e0c8c))
- Fix a bug where formatting errors could cause a deadlock ([8978c40](https://github.com/smoelius/rustdoc-prettier/commit/8978c4047d55063ec2b27d8592ddc97cce0aca97))
- BREAKING: No longer format hidden files ([6df3907](https://github.com/smoelius/rustdoc-prettier/commit/6df3907df210826524e0f6ada758d917cdd776f0))
- Dependency updates
  - `rewriter` upgraded to version 1.0

## 1.0.0

- BREAKING: Honor `comment_width` fields in `rustfmt.toml` files ([53be083](https://github.com/smoelius/rustdoc-prettier/commit/53be083d5c39f677be08cf5b89c48c9ad4d79b10))
- Support `--version` ([a3baf13](https://github.com/smoelius/rustdoc-prettier/commit/a3baf132821c2a715bbdf1db096562d97ebc9314))
- Fix `rustfmt` links ([9117652](https://github.com/smoelius/rustdoc-prettier/commit/9117652b4d3fbb75b3bacc33c7e9da99a7cbb488))

## 0.7.5

- Be more tolerant of errors on macOS ([41b049f](https://github.com/smoelius/rustdoc-prettier/commit/41b049f580e9c24bbcff11ca516040fa51fee3ee))
- Dependency updates
  - `elaborate` upgraded to version 2.0

## 0.7.4

- Eliminate use of deprecated `glob` method ([ab6a5ea](https://github.com/smoelius/rustdoc-prettier/commit/ab6a5eaee584ce2d3bb03e6dbb580f026c694883))

## 0.7.3

- Dependency updates
  - `itertools` upgraded to version 0.15

## 0.7.2

- Dependency updates
  - `elaborate` upgraded to version 1
  - `toml` upgraded to version 1

## 0.7.1

- Exit gracefully when `try_send` fails ([#102](https://github.com/smoelius/rustdoc-prettier/pull/102))

## 0.7.0

- Adjust help message ([#94](https://github.com/smoelius/rustdoc-prettier/pull/94))
- FEATURE: Check whether `prettier` is installed before attempting to run it ([#95](https://github.com/smoelius/rustdoc-prettier/pull/95))

## 0.6.1

- Ignore one more `NotFound` error ([#77](https://github.com/smoelius/rustdoc-prettier/pull/77) was incomplete) ([#84](https://github.com/smoelius/rustdoc-prettier/pull/84))
- Use `elaborate` for better error reporting ([#85](https://github.com/smoelius/rustdoc-prettier/pull/85))

## 0.6.0

- FEATURE: Tolerate [`NotFound`](https://doc.rust-lang.org/std/io/enum.ErrorKind.html#variant.NotFound) errors ([#77](https://github.com/smoelius/rustdoc-prettier/pull/77) and [#79](https://github.com/smoelius/rustdoc-prettier/pull/79))

## 0.5.1

- Improve error messages; don't require `assert_cmd` to install ([#66](https://github.com/smoelius/rustdoc-prettier/pull/66))

## 0.5.0

- FEATURE: Raise an error when no matching files are found ([#64](https://github.com/smoelius/rustdoc-prettier/pull/64))
- FEATURE: Properly handle `--check` ([#61](https://github.com/smoelius/rustdoc-prettier/pull/61))

## 0.4.0

- FEATURE: Search parent directories for a rustfmt.toml file ([6cce81f](https://github.com/smoelius/rustdoc-prettier/commit/6cce81f36a307dd66e7c40427f2ce7fde0a4c2b3))
- Upgrade `rewriter` to version 0.2 ([878f571](https://github.com/smoelius/rustdoc-prettier/commit/878f571073d5075122778fda12aaced76939adf5))

## 0.3.0

- FEATURE: Spawn no more than `std::threads::available_parallelism() - 1` threads at any time ([#32](https://github.com/smoelius/rustdoc-prettier/pull/32))

## 0.2.0

- Improve help message ([055aebc](https://github.com/smoelius/rustdoc-prettier/commit/055aebccef6a09ee5ac0ef14383f592a23bf6360), [8cf6c6f](https://github.com/smoelius/rustdoc-prettier/commit/8cf6c6f26fe8a4346a5b0569ede4552ae61f89f8), and [8217aeb](https://github.com/smoelius/rustdoc-prettier/commit/8217aebcd2d230276e67e42257a6b9d345451d67))
- FEATURE: Support glob patterns ([5c33ddf](https://github.com/smoelius/rustdoc-prettier/commit/5c33ddfde42e8d807a9b553748a0b89b99df7e71))

## 0.1.1

- Improve error messages ([#3](https://github.com/smoelius/rustdoc-prettier/pull/3))
- If the current directory contains a rustfmt.toml file with a `max_width` key, use it to generate a `--max-width` option ([#4](https://github.com/smoelius/rustdoc-prettier/pull/4))

## 0.1.0

- Initial release
