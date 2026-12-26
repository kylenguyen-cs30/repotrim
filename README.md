# repotrim

Trim repository context for LLMs and AI coding harnesses.

## Install

```bash
brew tap kylenguyen-cs30/tap
brew install repotrim
```

Or build from source with Cargo:

```bash
cargo install --path .
```

## Usage

```bash
# Trim one or more focal files
repotrim src/main.rs src/lib.rs

# Print the JSON token ledger instead of the Markdown bundle
repotrim src/main.rs --json
```

## License

MIT
