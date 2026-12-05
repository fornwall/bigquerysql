# bigquerysql

A dependency-free BigQuery GoogleSQL parser and analyzer returning a resolved,
type-checked AST. Valid but unsupported GoogleSQL returns `Error::Unsupported`,
distinct from invalid syntax.

Use `parse`, `parse_expression`, or `parse_type` for syntax trees with source spans.
Use `analyze` or `analyze_with` to resolve names and types against a `Catalog`;
`AnalyzeOptions` configures parameters and analysis context. Inspect the result
through `Analysis::statement`. `statements` and `analyze_statements` iterate over
multiple statements without executing them or applying their DDL.

Parsing and analysis require `REQUIRED_STACK_SIZE` (2 MiB) of available stack.
Recursion guards do not enlarge the stack; allow extra space for caller frames
and catalog callbacks that reenter analysis.

```rust
use bigquerysql::{REQUIRED_STACK_SIZE, SimpleCatalog, analyze};

let worker = std::thread::Builder::new()
    .stack_size(REQUIRED_STACK_SIZE)
    .spawn(|| -> bigquerysql::Result<()> {
        let analysis = analyze("SELECT 1 + 2 AS answer", &SimpleCatalog::new())?;
        assert!(analysis.deprecation_warnings().is_empty());
        Ok(())
    })?;
worker.join().expect("analysis thread panicked")?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Runtime evaluation uses caller-supplied callbacks for script expressions,
options, and table snapshots. The engine owns storage and clock-dependent checks.

Stack tests cover parser-produced trees, not arbitrarily deep caller-built trees.
See [AGENTS.md](AGENTS.md) for development and evidence rules.
