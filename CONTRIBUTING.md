# Contributing to Omni Agent

Thank you for your interest in contributing to **Omni Agent**!

## Development Setup

```bash
git clone <your-repo-url>
cd omni-agent
cargo test
```

## Coding Guidelines
- Keep crates modular inside `crates/`.
- Run `cargo fmt` and `cargo test` before opening a pull request.
- Never commit API keys, personal URLs, or local `config.toml` files.
- Add unit tests for new tools, parsers, memory guards, or routing logic.
