---
name: check-canary
description: Run the relevant offline Canary checks for a change and report any coverage gaps.
agent: agent
---

Use the [Canary QA skill](../../.agents/skills/canary-qa/SKILL.md) to validate
the requested change. If no scope was supplied, inspect the staged, unstaged
and new files in this checkout. If the checkout is clean, run `npm test`.

For each behavior at risk, identify the check you ran and its result.
Keep this a validation pass and leave the source and Git index untouched.
