# Security policy

## Reporting a vulnerability

Please report security issues privately, through GitHub's security advisories:

1. Go to the repository's **Security** tab.
2. Choose **Report a vulnerability**.
3. Describe the issue, the affected version or commit, and how to reproduce it.

Direct link: <https://github.com/test-zeus-ai/testzeus-hearth/security/advisories/new>

Do not open a public issue, pull request or discussion for a vulnerability. Do not include real
API keys, agent tokens or customer data in the report.

## What to expect

- We acknowledge a report within 3 working days.
- We confirm or rule out the issue, and tell you our plan, within 10 working days.
- We fix confirmed issues in a private fork, publish an advisory with the release that fixes them,
  and credit you unless you ask us not to.

## Supported versions

Hearth is before 1.0. Security fixes go into the latest release only.

## Scope

In scope: the gateway, operator, browser node, device agent, CLI, Helm chart and web UI in this
repository. Examples of what we want to hear about:

- A key of one team reading or controlling another team's sessions, artifacts or apps.
- A page or app under test escaping its browser pod or device, or reaching addresses the
  NetworkPolicies should block.
- An agent token speaking for devices of another host.
- Ways to make a device fetch an arbitrary URL.

Out of scope: vulnerabilities in browsers, Playwright, Selenium, Appium or Kubernetes themselves
(report those upstream), and setups that turn off the chart's protections (for example
`browser.networkPolicy.enabled: false`).

The threat model is described in the [Security guide](https://test-zeus-ai.github.io/testzeus-hearth/guide/security/).
