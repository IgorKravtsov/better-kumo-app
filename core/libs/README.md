# Standalone crates

Crates for outside services and generic libraries that know nothing about Kumo or Kumospace, so they can be reused
and later move to their own repositories (ADR 0004). Each has a self-contained manifest, its own version and
`publish = false`; `scripts/check-libs.sh` keeps them free of Kumo.
