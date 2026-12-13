---
date: 2026-12-13
status: proposed
---

# Verify scan integrity locally before release

## Context

A valid image chunk can belong to another side.
[Recorded scans](verify-with-an-emulator-and-explicit-hardware-runs.md) leave gaps at counter limits and during interrupted transfers.

## Decision

Keep fast regressions in the workspace checks.
Before a [release build](../releases.md), verify the selected commit in a clean checkout.
Use [Kani](https://model-checking.github.io/kani/reference/attributes.html) on production transitions, compare transfers with an independent queue, and [test mutations with callers](https://mutants.rs/workspaces.html).
Run one bounded Linux container at a time.
Reuse results only for matching inputs, tools, and settings.

## Alternatives

Running every mutation on every pull request would catch gaps earlier.
The repeated builds would delay routine checks.
Package tests alone can miss failures in callers.

## Consequences

Local verification takes time and disk space.
The bridge proof covers up to six operations after reservation with two queue slots.
Hosted jobs still build and exercise each platform archive and attest its origin.
Revisit the split if local verification delays releases.

## Confirmation

Reject a mismatched commit, an unreachable required case, an incomplete run, or a surviving mutation.
Keep a regression for each fault the gate exposes.
