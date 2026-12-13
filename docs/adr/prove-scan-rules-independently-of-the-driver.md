---
date: 2026-12-13
status: proposed
---

# Prove scan rules independently of the driver

## Context

The driver and a proof can both accept a failed end command.
[Section 8.1](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L583-L607) calls for a sense request on `CHECK CONDITION`.
[Recorded scans](verify-with-an-emulator-and-explicit-hardware-runs.md) show successful endings.

## Decision

Express each decision as independent predicates over wire observations and job progress.
Keep the rules in verification code without driver types or constants.
Use [Kani](https://model-checking.github.io/kani/reference/attributes.html) to prove that exactly one rule applies, prove the resulting safety properties, and compare the driver with the rules.
Separate [observed protocol facts](trace-each-protocol-fact-to-a-verified-source.md) from host policy.

## Alternatives

Proofs based on driver states alone can preserve a mistaken interpretation.
Generating the driver from the rules would remove the independent comparison.

## Consequences

Reviewers must reconcile two representations with the cited sources.
A proof can't establish what unobserved firmware sends.
Revisit the interpretation when a capture contradicts a rule or the vendor publishes the protocol.

## Confirmation

Reject missing and overlapping rules, incorrect interpretations of recorded replies, and divergent driver transitions.
Run the [local release checks](verify-scan-integrity-locally-before-release.md) before distribution.
