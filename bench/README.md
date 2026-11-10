# bench

Benchmarks of the app. Design: [TOKEN_BUDGET.md](https://github.com/veqzo/seiri/blob/main/TOKEN_BUDGET.md#benchmark-design), [PERFORMANCE.md](https://github.com/veqzo/seiri/blob/main/PERFORMANCE.md).

- Token benchmark: measures the real startup context of an agent with an isolated config dir (`CLAUDE_CONFIG_DIR` set to a temp dir). It never uses the user's own config.
- Performance benchmarks: client targets PC-1 to PC-9.
