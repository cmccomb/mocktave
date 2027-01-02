# Changelog

## 0.1.8

- Expose `stdout()` and `stderr()` on successful evaluations across Docker,
  native, and bundled Octave. Docker saves the workspace separately, so callers
  can read process output through the stream methods and workspace text through
  `raw`.
- Preserve line breaks, including embedded CRLF, in UTF-8 workspace strings.
- Read complex scalars inside cell arrays and report the expected conversion
  type for real and imaginary tuples.
- Parse wrapped dense matrices with their declared dimensions and format matrix
  arguments as Octave row literals when calling wrapped functions.

## 0.1.7

- Preserve row and column positions when reading two-dimensional cell arrays.
- Convert empty numeric matrices to empty Rust vectors.
- Preserve empty Octave strings in workspaces and cell arrays.
- Read Octave’s scalar `NA` as `NaN`, consistent with matrix entries.

## 0.1.6

- Add `native` and `bundled` Cargo features alongside the existing Docker default.
  `bundled` embeds a verified private Octave runtime and its numerical libraries;
  `native` uses an installed executable. Existing `eval`, `wrap`, and result APIs
  follow the selected feature without application changes.
- Add fallible `try_eval` and an explicit backend selector for applications that
  enable multiple backends. Native evaluations use separate workspace files and
  report launch, execution, and workspace errors with diagnostics.
- Publish pinned bundles with corresponding sources for macOS ARM64/Intel and
  Linux ARM64/x86-64. Windows bundling remains pending source packaging.
- Fix diagonal-matrix parsing and propagate Docker execution failures.
- Verify bundled consumers after relocation with an empty PATH, and qualify
  native and bundled backends in platform CI.
