# Contributing to Canary

Thank you for your interest in contributing to Canary! This document provides guidelines for contributing to the project to ensure a smooth and effective collaboration.

## Code of Conduct

This project adheres to the [Contributor Covenant Code of Conduct](https://github.com/opentibiabr/canary/blob/main/CODE_OF_CONDUCT.md). By participating, you are expected to uphold this code. Instances of abusive, harassing, or otherwise unacceptable behavior may be reported by contacting the project team at email: opentibiabr@outlook.com or discord: https://discord.com/invite/gvTj5sh9Mp

## Project Roadmap

- The Canary project is part of a larger ecosystem within the Open Tibia BR organization, which includes various projects focused on enhancing and innovating within OT server development. You can follow our shared roadmap, encompassing projects like Canary, OTServBR, and OTServBR-Global, among others, in the projects section on GitHub: [Open Tibia BR - Project Roadmap](https://github.com/orgs/opentibiabr/projects).

- This roadmap aims to ensure alignment of initiatives and prioritize the development of improvements and new features that benefit the community. Community participation is crucial, and we encourage contributors to review the roadmap before proposing major changes, to ensure these align with the strategic direction of our projects.


## Getting Started

### Issues

- **Bug Reports**: If you encounter any bugs or issues while using Canary, please submit them via our [bug report template](https://github.com/opentibiabr/canary/blob/main/.github/ISSUE_TEMPLATE/bug.yaml).
- **Feature Requests**: If you have any ideas for features or enhancements, you can submit them through our [feature request template](https://github.com/opentibiabr/canary/blob/main/.github/ISSUE_TEMPLATE/request.yaml).

Please provide as much relevant information as possible, including logs, screenshots, or other details to help the team understand the problem or your request.

### Pull Requests

To contribute code to the project, please follow these guidelines:

1. **Fork the Repository**: Fork the Canary repository and create your own branch to make changes.
2. **Follow the Style Guides**: The project uses **Clang Format** for C++ and **Lua Format** for Lua scripts. It is important that your code follows these styles. We use GitHub Actions (GHA) for formatting checks, so make sure to format your code properly before submitting.
3. **No Complex Lua Scripts**: Contributions involving Lua scripts should focus on simple and efficient implementations. Performance-heavy features should be implemented in C++, and contributions that introduce overly complex Lua scripts may be rejected in favor of a C++ implementation.
4. **Database Standards**: We use an advanced key/value system for data storage called "KV System." We do not accept new tables in the MySQL database. All persistent data must be integrated using the KV system, which includes a protobuf-based abstraction for performance and integration. Please refer to the [KV System README](https://github.com/opentibiabr/canary/blob/main/src/kv/README.md) for more information.
5. **PR Guidelines**: Use our [Pull Request Template](https://github.com/opentibiabr/canary/blob/main/.github/PULL_REQUEST_TEMPLATE.md) when submitting a pull request. Ensure your PR:
   - Follows the project coding standards.
   - Contains relevant descriptions and details about the changes.
   - Respects project maintainers' decisions. Some contributions may not be merged immediately or might be rejected due to internal project priorities.
6. **Do Not Use Legacy Storage System**: Pull requests that introduce new features using the legacy storage system will not be accepted. Contributors must adopt the "KV System" to ensure compatibility with our modern approach.

## Development Standards

### Code Quality
- Follow modern C++20+ standards when contributing to the codebase.
- Ensure that your code is well-documented. Comments should be in English, and special attention should be given to areas that are hard to understand.

### Formatting and Style
- **C++**: Code must be formatted with **Clang Format** according to the project's style configuration.
- **Lua**: Scripts must follow the formatting provided by **Lua Format**.

We recommend using the provided GitHub Actions to validate the formatting before submitting any pull requests.

### Local checks for coding agents

From the Canary root on Linux or Ubuntu WSL, use Node.js 18+ and the
[quick check prerequisites](tests/README.md#quality-checks). Put the Python
environment with pytest and Ruff from the [development lock](deployment/brain/requirements-dev.lock)
on `PATH`, along with Lua 5.1 and LuaJIT.

```sh
npm ci
npm test
npm run lint
npm run format:check
npm run harness
```

`npm test` exercises the agent hooks with simulated events, then runs the
existing Lua and WSL quick checks. Lint and formatting cover the QA runner
and the hook code and tests. On WSL the test command also recognizes the
optional `~/.local/share/tibia-qa` environment. For a change to the
[Brain worker](deployment/brain/README.md) or the
[voxel explorer](deployment/web/voxel-explorer/README.md), install that
component's dependencies and run `npm run test:brain` or `npm run test:voxel`.
The harness score checks configuration files.
Use the [test guide](tests/README.md) for native and integration coverage.

To enable the [pre-commit checks](.pre-commit-config.yaml) in a checkout
with its own Git hooks, run `pre-commit install` with
[pre-commit](https://pre-commit.com/) installed. Keep Ruff on `PATH` when
committing. The checks report staged whitespace and conflict markers and
check changed Python files in QA, the agent hooks and Brain without rewriting them.

The [canary-qa skill](.agents/skills/canary-qa/SKILL.md) and the Copilot
prompt `/check-canary` select checks for a change. The Claude Code subagent
`canary-regression-reviewer` reviews whether a test covers the defect.
The [Copilot hooks](.github/hooks/canary.json) request confirmation for
direct Docker volume removals and flag possible merge markers in edits.
Copilot can deny a request when no user is available to answer it. See the
[hook reference](https://docs.github.com/en/copilot/reference/hooks-reference).
These hooks inspect tool arguments only. Indirect calls through scripts or shell
expansions can escape detection.

## Communication

Please use a respectful and welcoming tone when communicating with others. We aim to foster a positive and friendly community, so be mindful of others' perspectives and experiences.

If you need to reach out to project maintainers for any assistance or inquiries, feel free to contact us at opentibiabr@outlook.com.

## Review Process

- Pull requests will be reviewed by the project maintainers. Please be patient, as it may take some time to get feedback.
- Contributors must be prepared for their PRs to be modified or even rejected. Reasons for this include internal priorities, a need for better performance, or violations of contribution guidelines.

## Best Practices
- Respect the project standards and guidelines.
- Make small, focused pull requests, as it makes the review process easier.
- Write tests where possible to ensure that your changes do not introduce new issues.
- Provide clear descriptions in your commits and pull requests.
- Ensure that new features are properly integrated with existing systems.

## Advanced Contribution
- **Complex Systems**: For features that impact performance or require deeper integrations, discuss them with the maintainers before implementation.
- **KV System Usage**: All persistent data should leverage the KV system. It allows for efficient data mapping, storing complex structures seamlessly. Learn more about the KV system [here](https://github.com/opentibiabr/canary/blob/main/src/kv/README.md).

Thank you for your contributions and for helping make Canary better!

