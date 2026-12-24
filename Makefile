# Hearth developer commands. `make help` lists them; each wraps the commands CI runs.

SHELL := /bin/sh
PLAYWRIGHT ?= 1.65
TAG ?= dev
DOCS_VENV ?= .venv

.DEFAULT_GOAL := help

.PHONY: help
help: ## List the targets
	@awk 'BEGIN { FS = ":.*## " } /^[a-zA-Z0-9_-]+:.*## / { printf "  \033[1m%-14s\033[0m %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

.PHONY: build
build: ## Build every crate (debug) and the web UI
	cargo build --workspace --locked
	cd ui && npm ci && npm run build

.PHONY: test
test: ## Run Rust and UI unit tests (set HEARTH_TEST_REDIS for the Redis script tests)
	cargo test --workspace
	cd ui && npm test

.PHONY: lint
lint: ## fmt, clippy, cargo-deny, UI lint and typecheck, helm lint, shellcheck
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo deny check
	cd ui && npm run lint && npm run typecheck
	helm lint charts/hearth
	scripts/test-chart.sh
	shellcheck -s sh install.sh scripts/test-install.sh scripts/test-chart.sh
	cmp install.sh docs/install.sh

.PHONY: fmt
fmt: ## Format Rust code
	cargo fmt --all

.PHONY: crds
crds: ## Regenerate the chart's CRDs from the operator's types
	./scripts/gen-crds.sh

.PHONY: images
images: ## Build the gateway, operator and browser images (TAG, PLAYWRIGHT)
	docker build --target gateway -t hearth-gateway:$(TAG) .
	docker build --target operator -t hearth-operator:$(TAG) .
	docker build --target browser -t hearth-browser:$(PLAYWRIGHT) .
	docker build --target browser-webdriver -t hearth-browser-webdriver:$(TAG) .

.PHONY: up
up: ## Run a farm on kind from your local images (run `make images` first)
	cargo run -p hearth-cli -- up local --chart charts/hearth --local-images --tag $(TAG) --playwright $(PLAYWRIGHT)

.PHONY: down
down: ## Delete the local kind cluster
	cargo run -p hearth-cli -- down

.PHONY: e2e
e2e: ## End-to-end tests against the farm from `make up`
	cd e2e && npm ci && ./run.sh

.PHONY: installer
installer: ## Test install.sh against a fake release
	scripts/test-install.sh install.sh sh
	cp install.sh docs/install.sh

.PHONY: docs
docs: ## Build the docs site with --strict (in a local venv)
	test -d $(DOCS_VENV) || python3 -m venv $(DOCS_VENV)
	$(DOCS_VENV)/bin/pip install -q -r site/requirements.txt
	$(DOCS_VENV)/bin/mkdocs build --strict -f site/mkdocs.yml

.PHONY: docs-serve
docs-serve: ## Serve the docs on http://127.0.0.1:8000
	test -d $(DOCS_VENV) || python3 -m venv $(DOCS_VENV)
	$(DOCS_VENV)/bin/pip install -q -r site/requirements.txt
	$(DOCS_VENV)/bin/mkdocs serve -f site/mkdocs.yml
