#!/usr/bin/env just --justfile

release:
  cargo build --release    

local-install: test
  cargo install --path .

uninstall:
    cargo uninstall release_notes_tool

test:
  cargo test

format:
    cargo fmt

check-format:
    cargo fmt --check

lint:
    cargo clippy --all-targets

fix-lint:
    cargo clippy --all-targets --fix