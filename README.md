# oms-frontend-tui

Interactive terminal interface for [OMS](https://github.com/Oh-My-Soup/oms-next): chat, streamed replies, tool output and approval prompts.

## Use

The TUI is part of the default `oms-next` build. If your build leaves it out, enable it:

```bash
oms-next module enable tui --apply
```

Then start it. Running `oms-next` with no subcommand does the same as `oms-next tui`.

```bash
oms-next tui
```

- Chatting needs a provider module and its credentials. The TUI still opens without them.
- `--theme` takes `dark`, `light`, `alabaster` or `amethyst`. The config key is `theme`.
- `--shape` sets the input box style: `band`, `box`, `claude`, `pi`, `borderless`, `rule`, `field` or `rail`. The config key is `composer_shape`.
- `/settings` changes these and other settings while the TUI runs, and `/resume` goes back to a saved session.

See the [TUI guide](https://github.com/Oh-My-Soup/oms-next/blob/main/docs/tui.md) for commands and shortcuts.

It runs on Linux, macOS and Windows. The guide says which keys differ between terminals.

## Development

Requires Rust 1.100.1. Clone `oms-contracts` next to this repo.

```bash
cargo test
```

## License

[MIT](LICENSE)
