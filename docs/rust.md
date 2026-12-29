# How Rust dependencies are resolved

[README](../README.md) · [Français](fr/rust.md)

Capture reads Rust syntax without compiling the project. It records a dependency when the source proves it, and reports what it cannot resolve. After upgrading ArchTuner, regenerate forecasts with `archtuner optimize`.

## Projects in a folder

A repository can hold Rust next to other languages, with no `Cargo.toml` at its root. Each folder with a `Cargo.toml` is then read as described here, with the workspace and the packages below it, and the [portable profile](../crates/capture/PORTABLE.md) reads everything else. Projects side by side can use each other through path dependencies. `exclude_paths` applies to all of it. The report stays that of the portable profile, and `scan` shows how many modules were read this way. `coverage.rust` has the counters of this page.

A `Cargo.toml` among tests or fixtures does not make a project, and files that no target uses are left out. When a manifest cannot be read, a note says so and the folder keeps the portable profile, which misses many links. Advice on how to break cycles has more facts about Rust when you run `archtuner optimize --root FOLDER` on the folder itself.

With a `Cargo.toml` at the root, only Rust is read. `--portable` reads all the languages, and all the Rust without any manifest.

## Imports and qualified paths

Capture reads each package’s edition, including workspace inheritance. Rust 2015 bare imports start at the target root. In newer editions a child module can shadow an external dependency, while `::` selects the external crate. Capture tracks declared `extern crate` aliases and maps explicitly imported `#[macro_export]` macros to their defining file within the target. User-defined macro calls remain opaque. A direct, unshadowed unit variant in a match arm can establish use of a local enum glob in the same block.

Block imports apply to the entire enclosing block and its descendants. Capture follows named and grouped aliases, including forward references. It checks active, unshadowed uses before accepting wildcard imports. Several enum globs can coexist in one block if their active variants have distinct names.

```rust
fn read() {
    use crate::catalog as api;
    api::load();
}
```

The alias above stays inside `read`. A direct path like `crate::catalog::Product::new()` can identify a dependency on the file providing the type. If the import already supplies the type, `Product::new()` does not count the same reference twice. Capture also recognizes generic type parameters, `Self` in traits and implementations, primitive types and common prelude names. It determines the dependency owner without checking that the associated member exists.

For Rust, `scan --json` and `check --json` report `block_imports`, `unresolved_block_imports`, `qualified_paths` and `unresolved_paths`. Block imports are a subset of imports. Qualified paths are counted separately. `path_issues` lists up to five locations. The reconciliation report includes the candidate counters under `observed`. Strict checking still requires complete imports. With `reconcile --fail-on-mismatch`, only a complete match succeeds.

## Methods and macros

```rust
use crate::domain::Gauge;

fn check(g: &Gauge) {
    assert!(g.read() > 0);
}
```

If `domain.rs` defines the type and `provider.rs` contains its unique accessible inherent method `read`, the graph records both dependencies. The edge to the implementation carries the `method` context and call line. A data extraction retains links to methods that stay in the original module. See `projection.method_clients` for the affected callers.

Capture tracks `self`, concrete parameter and variable types, direct fields and selected constructors returning `Self`. It checks the receiver, name, argument count and visibility. Traits, external types, unproven specializations and unknown return chains may still report `method_dispatch`. Static dependency capture does not type-check the project.

For recognized forms of `vec!`, `assert!`, `matches!`, `format!`, `write!` and related standard macros, capture visits the argument expressions without expansion or execution. This may expose new dependencies or unresolved calls. Shadowed, custom and unsupported invocations remain `opaque_macro`. Includes still prevent a complete match.

| Rust counters | Total | Handled | Uncertain |
|---|---|---|---|
| Methods | `method_calls` | `resolved_method_calls` | `unresolved_method_calls` |
| Macros | `macro_calls` | `analyzed_macro_calls` | `opaque_macro_calls` |

The counters in `scan --json`, `check --json`, `coverage.json` and the `observed` section of `reconcile` count visited occurrences, including multiple calls on one line. Public diagnostics are grouped by file, line and reason. Calls hidden inside opaque macro arguments are not counted separately.

## Return types and moved implementations (0.10)

```rust
let meter = Meter::new();
let value = meter.read().value();
```

The type, its constructor and its methods can live in separate files. The `factory` context identifies the provider of a recognized associated function. The `method` context identifies the provider of an attributed method call. Capture follows explicit local and `Self` return types, including references, and successive fields. Propagation stops at an uncertain step or after 32 steps.

For `let x: Container<_> = TEXT.parse()?;`, a string literal or a local literal constant and a unique active implementation of `std::str::FromStr` or `core::str::FromStr` can establish the type arguments. The standard call on the string may remain unresolved. Unconstrained implementations over distinct generic parameters can apply uniformly. A method name alone never selects a specialization.

For a generated port based on a single imported, self-contained type, the forecast can model moving its implementation with the type. Identified calls follow the port. Imports that still use the original facade keep their dependency. Call-only links are separate from imports. A port leaving the endpoints in the same cycle is excluded with `port_cycle_remains` and remains available through `reconcile --action ID` for review.

The `coverage_evidence.relocated` counter separates unresolved calls moved with their implementation from added and removed occurrences. Up to 30 pairs appear in `relocation_examples`. The changed context remains a blocker. Replaying a legacy 0.5 decision preserves the original projection.

## Method resolution and platform checks (0.11)

For `load()?.read()`, capture follows the declared success type of an accessible, synchronous, non-generic function. The same rule applies to simple `Some(x)` and `Ok(x)` bindings in `if let` and `match`. For a borrowed container, explicit `mut` bindings and borrowed payloads remain unresolved. A mutable local can call an inherent method requiring `&mut self`. An implementation of a trait can also call inherent methods on its concrete `self`.

`resolved_method_calls` combines `local_method_calls` and `standard_method_calls`. Only the former can create a local method dependency. The standard library subset checks the receiver path, method, argument count and borrow. It covers selected synchronization, collection, string, option and result operations. This is static attribution. It does not check argument types, expand arbitrary macros or resolve dynamic dispatch.

When unchanged files contain the remaining unknown `cfg(target_os = …)` conditions and other uncertain sites are stable, `reconcile` can replay the action for each named OS (up to eight) and all remaining values together. The JSON report lists the successful projections in `coverage_evidence.target_os_checks`, with `null` for the remaining values. Each projection needs complete imports, matching topology and unchanged uncertainty. The neutral capture retains its limits and `neutral_blockers`. The strongest verdict from this check is `observed_match` (strict exit 1). These projections do not compile or run the project on those systems.

## Collections and paths (0.12)

```rust
fn sample(values: &[Meter]) -> Option<u64> {
    let first = values.first()?;
    Some(first.read())
}
```

With a known element type, the slice lookup counts as a standard library call. The call to `read` can add a dependency on the module implementing `Meter::read(&self)`. Capture follows shared elements from `first()`, `last()` and simple loops over borrowed slices, vectors and their shared iterators. It also checks shared access through standard `Rc` and `Arc`.

The resolver recognizes selected iterator adapters, paths and path buffers, string literals, collection methods and integer operations. It checks the receiver, argument count and competing method names. It does not infer a transformed item from `map`, a collection type from `collect`, or an element from an arbitrary range. Unknown signatures, layered references and competing traits can leave a call unresolved. This static projection does not type-check arguments or analyze external trait implementations.

Recreate your forecast with `archtuner optimize` on the original tree after upgrading. Only `match` passes `reconcile --fail-on-mismatch`. The counters `local_method_calls` and `standard_method_calls` distinguish the two origins.

## Receivers, indexing and closures (0.13)

```rust
pub fn sample(rows: &[Meter], i: usize) -> Option<u8> {
    let meter = rows.get(i)?;
    Some(meter.read())
}
```

With a proven scalar index, ArchTuner can link `read()` to the module implementing the method on `Meter`. A range selects a slice. An unknown index type, custom indexing, a transformed iterator item or a possible competing method can leave the destination unresolved.

Capture also follows simple closure parameters on shared slice iterators, explicit `Option<Self>`, `Result<Self, E>`, `Rc<Self>` and `Arc<Self>` returns on non-generic implementations, and implementations over distinct unconstrained lifetimes. It uses the declared type in the provider's scope. Selected string, numeric, time and shared cell operations are recognized. A `format!` or `vec!` result is used only when the standard macro checks succeed. No user macro is expanded.

After upgrading, run `archtuner optimize` again on the original tree. Only `match` passes the strict reconciliation check. Rust inference remains a static approximation.

## Tuples, clones and forwarded macros (0.14)

```rust
fn sample(pair: Option<(Meter, u8)>) -> Result<u8, ()> {
    let (meter, _) = pair.ok_or(())?;
    Ok(meter.read())
}
```

The declared tuple position identifies the type of `meter`. Capture follows simple tuple bindings and numeric fields, selected `Option` and `Result` operations that preserve the success type, and explicit returns of associated functions called through `Self`. Shared access stays shared. A transformation such as `map` can change the type, so the input type is discarded.

Capture also checks explicit concrete `Clone` implementations, integer conversions and the outer family of simple generic aliases. An alias can reorder its type parameters. Its first argument alone does not establish a method target.

The new `forwarded_macro_calls` counter is a subset of `analyzed_macro_calls`. It counts local exported macros with one recognized arm forwarding a receiver, an event and formatted arguments to one method. Each forwarded call and each method in the arguments enters the method totals once. This can expose additional unresolved calls. No macro code runs. Ambiguous imports, extra statements and unsupported definitions stay opaque.

Regenerate the decision with `optimize` before using `reconcile`. The strict check still requires `match`. An `observed_match` means the visible graph agrees but coverage is incomplete.

## Map values and aliases (0.15)

```rust
use std::collections::HashMap;

fn sample(rows: &HashMap<u8, Meter>) -> Option<u8> {
    Some(rows.get(&0)?.read())
}
```

The value type in this map is `Meter`. Capture follows a shared lookup through `?` or `unwrap()` to find the module implementing `read`. A writable entry can supply a mutable value. A transformation such as `map` can change its type and stops this inference.

- For simple two-element type aliases, the substituted type is resolved where the alias is used. The fixed element is resolved where the alias is defined. This works through selected `Result` and `Option` returns.
- A local trait signature can establish that a method returns a reference to `dyn Any`. Capture can recognize a subsequent downcast while leaving the dynamic call unresolved.
- The standard library checks now cover formatting builders, filesystem metadata, time and selected numeric constants. Unix metadata extensions require an in-scope import. A competing trait, a shadowed name or insufficient write access can leave a call unresolved.

Regenerate decisions with `archtuner optimize` before using `reconcile`. Only `match` passes the strict check. A static match does not establish behavioral equivalence.

## Trait return types (0.16)

```rust
trait Load {
    fn row(&self) -> Option<Row>;
}

trait Store: Load {}

fn sample(store: &dyn Store) -> Option<u8> {
    Some(store.row()?.read())
}
```

The implementation of `row()` is chosen at runtime. Its declared return type still tells ArchTuner that `read()` applies to a `Row`. Capture follows a single chain of local supertraits and leaves the original dynamic call unresolved. A competing declaration, an associated output or an unsupported signature can stop propagation.

- Single-field enum variants, shared map iteration and simple `let ... else` bindings preserve the origin of the extracted value. A shared lookup never grants write access.
- Floating-point expressions require compatible primitive operands. The resolver also checks integer ranges, selected filesystem results and explicitly typed raw pointers. It distinguishes `*const` from `*mut` and stops at a pointer read. These checks do not establish pointer safety.
- A local macro that can introduce a binding can also shadow a name through an alias or wrapper. Capture tracks these cases without executing macros.

Regenerate decisions with `archtuner optimize` before using `reconcile`. Only `match` passes the strict check. A visible graph can agree with the forecast while some calls remain unresolved.

## Trait implementations (0.17)

```rust
struct Row(u8);
trait Read {
    fn read(&self) -> u8;
}
impl Read for Row {
    fn read(&self) -> u8 { self.0 }
}

fn total<I: IntoIterator<Item = Row>>(rows: I) -> u64 {
    let mut sum = 0;
    for row in rows {
        sum += u64::from(row.read());
    }
    sum
}
```

The `Item = Row` bound identifies the loop variable. When `Read` is in scope and its implementation is the only compatible one, ArchTuner attributes `row.read()` to the file containing `impl Read for Row`. Competing traits, an incompatible signature or a `dyn Read` receiver leave the call unresolved.

The scanner also follows named fields in the loop pattern and distinguishes values consumed by `Vec::into_iter` from shared references yielded by `iter`. After `enumerate`, the first element is an index. After `map`, the output type may change, so the input type is discarded. For raw pointers to primitive numbers, support is limited to local `as_usize` and `distance` extensions implemented for all sized pointees with the same pointer mutability.

Regenerate decisions with `archtuner optimize` before comparing a copy. If uncertainty remains, `reconcile --fail-on-mismatch` still exits with code 1 for `observed_match`.

## Enum fields and iterator items (0.18)

```rust
struct Row(u8);
impl Row {
    fn read(&self) -> u8 { self.0 }
}

enum Entry<T> {
    Ready(T, Row),
    Pending,
}

fn sample<T>(entry: &Entry<T>) -> Option<u8> {
    match entry {
        Entry::Ready(_, row) => Some(row.read()),
        Entry::Pending => None,
    }
}
```

The second field of `Entry::Ready` is a `Row` even when the first field has an unknown generic type. ArchTuner can link `read` to its implementation file. The shared borrow of `entry` still prevents mutation of `row`.

- Capture follows both slices from `split_at`, nested tuples in `enumerate`, and items after `skip`, `take` or `filter` on supported iterators. It keeps the accumulator and the current item of `fold` separate. A `map` that can change the item type ends that inference.
- A concrete local type can supply methods through `Box<T>` or `RefMut<T>`. A competing method on the box, a possible accumulator coercion or dynamic dispatch may leave the provider unresolved.
- The resolver recognizes more intermediate results on strings, paths and time values. It also checks the types of fields used as indices.

Regenerate the forecast with `archtuner optimize` before calling `reconcile`. Only `match` exits 0 in strict mode. Agreement on the observed graph cannot prove behavioral equivalence.
