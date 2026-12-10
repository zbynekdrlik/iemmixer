# Autopilot log

One line per ticket: issue, commits, RED -> GREEN tests, decisions, PR.

- #148 (dstack's NIC standard instead of own NIC values): PR 149 merged f93ee37a, 3.0.21. Commits 36f6d219 (bump), 66ff5d35 (nic-standard-apply + test_nic_standard_apply), RED bf9b4ef1 -> GREEN 92360c65 (test_provision: nic-standard step, iem-napi unit line, NapiTests EEE left to the standard, VerifyTests nic_standard, ProvisionShTests fetch at the pinned tag), 216cc70a (review: apply after the tc shaping + napi-priority --check, every NIC tried, Realtek-only entries, CheckerParityTests against dstack's checker at the tag), 9726e1d0 and 3692339d (fuzz lock at the bump, yanked pin-project-lite, ws GHSA). Decisions: tag pin in scripts/gen3/nic-standard.ref (v0.6.253); the apply parses ethtool itself and sets only an `equals` mismatch; dstack's checker is the verdict. The live box was set by hand with the stack serving (provision refuses a running stack): only the down NIC's TSO/GSO changed.
