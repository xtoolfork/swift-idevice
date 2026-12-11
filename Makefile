.PHONY: build spike lint

# Same rules and pin as xtool's .swiftlint.yml, so a package that builds here
# also passes `make lint` once vendored into xtool.
SWIFTLINT_VERSION = $(shell head -1 .swiftlint.yml | cut -d' ' -f2)
SWIFTLINT_BIN = .tmp/swiftlint/swiftlint-$(SWIFTLINT_VERSION)
SWIFTLINT_ARCH = $(subst aarch64,arm64,$(subst x86_64,amd64,$(shell uname -m)))
SWIFTLINT_OS = $(shell uname -s)
SWIFTLINT_URL = https://github.com/realm/SwiftLint/releases/download/$(SWIFTLINT_VERSION)/$(if $(filter Darwin,$(SWIFTLINT_OS)),portable_swiftlint,swiftlint_linux_$(SWIFTLINT_ARCH)).zip
SWIFTLINT_ORIG_BIN = $(if $(filter Darwin,$(SWIFTLINT_OS)),swiftlint,swiftlint-static)

build:
	scripts/build.sh

spike: build
	swift run IdeviceSpike list

lint: $(SWIFTLINT_BIN)
	$(SWIFTLINT_BIN) $(SWIFTLINT_FLAGS)
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings

$(SWIFTLINT_BIN):
	@rm -rf .tmp/swiftlint
	@mkdir -p .tmp/swiftlint
	curl -fSL $(SWIFTLINT_URL) -o .tmp/swiftlint/swiftlint.zip
	unzip -q .tmp/swiftlint/swiftlint.zip $(SWIFTLINT_ORIG_BIN) -d .tmp/swiftlint
	@rm -f .tmp/swiftlint/swiftlint.zip
	@mv .tmp/swiftlint/$(SWIFTLINT_ORIG_BIN) $@
	@ln -s swiftlint-$(SWIFTLINT_VERSION) .tmp/swiftlint/swiftlint
