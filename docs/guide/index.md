# Guides

Short guides, one task each. Start with [Getting started](getting-started.md).

## Start here

| Guide | What it covers |
| --- | --- |
| [Install the CLI](install.md) | The one-line installer, manual downloads, building from source, upgrading, uninstalling |
| [Getting started](getting-started.md) | A farm on your laptop with `hearth up local`, then a real cluster with Helm |
| [Architecture](architecture.md) | Gateway, operator, browser pods, device agents, Redis and storage, and how a session flows |
| [AWS and Google Cloud](cloud.md) | `hearth up aws` (EKS) and `hearth up gcp` (GKE Autopilot): what each creates, options, tearing down |
| [The hearth command](cli.md) | Every `hearth` command: setup, sessions, keys, apps, connect, doctor, MCP, skills |
| [QA agents and Hercules](qa-agents.md) | What a QA agent gets from Hearth; Hercules, the open-source QA agent, running its tests on your farm |
| [Videos](videos.md) | Short narrated videos of every part of Hearth, with the steps to do the same |
| [Coding agents](coding-agents.md) | The `hearth mcp` server for Claude Code, Codex, Cursor, VS Code and Gemini CLI; agent skills and the plugin marketplace |

## Connect your tests

| Guide | What it covers |
| --- | --- |
| [Playwright](playwright.md) | Node, Python, Java and .NET clients; matching versions; launch options; headless; CDP |
| [Selenium](selenium.md) | `/wd/hub` and the root endpoint; the key as basic auth; Chrome and Firefox; picking a pool |
| [Mobile devices](devices.md) | Appium on Android and iOS; `DevicePool`; in-cluster emulators; app upload and `hearth:app:` references |
| [Add a Mac](hosts.md) | Add a Mac with one pasted line, choose its simulators, drain, remove, reconnect, scale out |
| [Device agents on hosts](agents.md) | What `hearth-agent` does; configuring a host by hand in the chart values; networking |
| [The web UI](ui.md) | Sign in, sessions, live view, take control, recordings, apps, connect snippets |

## Run the farm

| Guide | What it covers |
| --- | --- |
| [Pools and scaling](pools-and-scaling.md) | `BrowserPool` and `DevicePool` fields, warm pods, the queue, scale-down, node autoscalers, upgrades |
| [Teams and keys](teams-and-keys.md) | The `Team` resource, key Secrets, session limits, `hearth key` |
| [Artifacts](artifacts.md) | What is stored, where, for how long; the bundled store or your own S3, GCS, R2 or MinIO |
| [Configuration](configuration.md) | Every Helm value |
| [Security](security.md) | Threat model: pod isolation, NetworkPolicies, hashed keys, agent tokens, app references |
| [Operations](operations.md) | Metrics, health endpoints, logs, upgrades, backup |
| [Troubleshooting](troubleshooting.md) | Real error messages and how to fix them |

## Reference

| Guide | What it covers |
| --- | --- |
| [HTTP API](api.md) | Every route the gateway serves, with request and response shapes |
| [Development](development.md) | Building images, running a local farm from source, the test suites |
| [Testing](testing.md) | What each test suite and scenario covers |

Runnable examples for every client live in the
[`examples/`](https://github.com/test-zeus-ai/testzeus-hearth/tree/main/examples) folder of the repository.
