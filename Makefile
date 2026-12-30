.PHONY: help setup toolchain decrypt build build-check flash ota monitor test lint clean
.DEFAULT_GOAL := help
SHELL := /bin/bash

ESP_RUST := 1.95.0.0
USB_PORT ?= /dev/ttyACM0
ESP_ENV := . $(HOME)/export-esp.sh 2>/dev/null; export RUSTUP_TOOLCHAIN=esp;

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-15s\033[0m %s\n", $$1, $$2}'

setup: ## Install tools via mise and configure hooks
	mise install
	@$(MAKE) --no-print-directory toolchain
	@git config core.hooksPath >/dev/null || mise exec -- pre-commit install
	@echo "✅ Toolchain ready"

toolchain: ## Install the Rust toolchain for the ESP32-S3
	mise exec -- espup install --std --targets esp32s3 --toolchain-version $(ESP_RUST)

decrypt: ## Decrypt WiFi secrets into env vars (from home-assistant-config)
	@mise exec -- sops -d ../home-assistant-config/esphome/secrets.sops.yaml | python3 -c "\
	import sys, yaml; s=yaml.safe_load(sys.stdin); \
	print(f'WIFI_SSID={s[\"wifi_ssid\"]}'); \
	print(f'WIFI_PASS={s[\"wifi_password\"]}')" > firmware/.env

build: decrypt ## Build firmware
	@$(ESP_ENV) set -a && source firmware/.env && set +a && \
	cd firmware && mise exec -- cargo build --release

build-check: ## Build firmware with dummy WiFi values (no secrets, do not flash)
	@$(ESP_ENV) export WIFI_SSID=dummy WIFI_PASS=dummydummy && \
	cd firmware && mise exec -- cargo build --release --locked

flash: decrypt ## Build and flash firmware
	@$(ESP_ENV) set -a && source firmware/.env && set +a && \
	cd firmware && mise exec -- cargo build --release && \
	mise exec -- espflash flash --port $(USB_PORT) --partition-table partitions.csv target/xtensa-esp32s3-espidf/release/reflow-oven

ota: decrypt ## Build and OTA flash over WiFi
	@$(ESP_ENV) set -a && source firmware/.env && set +a && \
	cd firmware && mise exec -- cargo build --release && \
	mise exec -- espflash save-image --chip esp32s3 target/xtensa-esp32s3-espidf/release/reflow-oven target/ota.bin && \
	echo "📡 Uploading $$(du -h target/ota.bin | cut -f1) to reflow-oven.home..." && \
	curl --connect-timeout 5 -m 90 -H "Expect:" --progress-bar -X POST --data-binary @target/ota.bin http://reflow-oven.home/ota >/dev/null
	@echo "⏳ Flashing & rebooting..."
	@for i in $$(seq 1 30); do \
		sleep 2; \
		if curl -s --connect-timeout 2 http://reflow-oven.home/status >/dev/null 2>&1; then \
			echo "✅ OTA complete — device is back online"; exit 0; \
		fi; \
	done; echo "⚠️  Device did not come back within 60s"

monitor: ## Serial monitor
	@$(ESP_ENV) mise exec -- espflash monitor --port $(USB_PORT)

test: ## Run unit tests (host, no hardware needed)
	@rustc --test --edition 2021 firmware/src/pid.rs -o /tmp/pid_test && /tmp/pid_test
	@rustc --test --edition 2021 firmware/src/profile.rs -o /tmp/profile_test && /tmp/profile_test
	@rustc --test --edition 2021 firmware/src/max31855.rs -o /tmp/max31855_test && /tmp/max31855_test

lint: ## Run the pre-commit hooks and scan the git history for secrets
	mise exec -- pre-commit run --all-files
	mise exec -- gitleaks git --redact --no-banner

clean: ## Clean build artifacts and decrypted secrets
	rm -f firmware/.env
	cd firmware && cargo clean
