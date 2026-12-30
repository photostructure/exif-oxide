.DEFAULT_GOAL := build

.PHONY: ast-check ast-test check check-fmt fmt lint yamllint unit-test test t codegen-test fix build install doc clean clean-generated clean-all check-deps check-perl codegen sync expression-analysis expression-analysis-force perl-setup perl-deps upgrade-gha upgrade audit tests verify preflight compat-gen compat-gen-force compat-manifest compat-test test-mime-compat binary-compat-test cmp compat compat-force compat-full help

# Check for required external tools
check-deps:
	@./scripts/check-deps.sh

# Check Perl files for syntax errors
check-perl:
	@./scripts/check-perl.sh


# Run all checks without modifying (for CI)
check: check-fmt lint yamllint check-perl

# Check formatting without modifying
check-fmt:
	cargo fmt --all -- --check

# Format code
fmt: check-deps
	@./scripts/fmt.sh

# Run clippy (Rust linter)
lint:
	cargo clippy --all-targets --all-features -- -D warnings

# Run yamllint on YAML files. No check-deps prerequisite: that would demand
# the full dev toolchain (rg, sd, shfmt, cargo-edit, cargo-audit) on CI
# runners that only run `make check`, and a missing yamllint already fails
# loudly on its own.
yamllint:
	yamllint .github/

# Run unit tests only (no integration tests)
unit-test:
	cargo test --all --features test-helpers

# Run all tests including codegen-test and integration tests
test:
	cargo test --all --features test-helpers,integration-tests

t: test

ast-check:
	cargo check --package ast

ast-test:
	cargo test --package ast

# Run codegen tests
codegen-check:
	$(MAKE) -C codegen check

# Run codegen tests
codegen-test:
	$(MAKE) -C codegen test

# Note: core module tests run as part of the main crate tests

# Fix formatting and auto-fixable clippy issues
fix: fmt
	cargo clippy --all-targets --all-features --fix --allow-dirty --allow-staged

# Build in release mode
build:
	cargo build --release

# Install the binary locally
install:
	cargo install --path . --force

# Generate documentation
doc:
	cargo doc --no-deps --open

# Clean build artifacts
clean:
	cargo clean

# Clean generated code (use with caution - requires regeneration)
clean-generated:
	$(MAKE) -C codegen clean

# Deep clean - removes all build artifacts and generated code
clean-all: clean clean-generated
	rm -rf target
	rm -rf codegen/target

# Extract EXIF tags from ExifTool and regenerate Rust code
codegen:
	@echo "🔧 Running code generation..."
	@$(MAKE) --no-print-directory -C codegen codegen
	
# Extract all ExifTool algorithms and regenerate code  
sync: codegen
	cargo build

# Generate expression analysis for required tags (composite dependencies and PPI patterns)
expression-analysis: docs/analysis/expressions/composite-dependencies.json docs/analysis/expressions/required-expressions-analysis.json
	@echo "✅ Expression analysis files are up to date"
	@echo "   - composite-dependencies.json: $$(jq '._metadata.total_tags' docs/analysis/expressions/composite-dependencies.json) composite tags"
	@echo "   - required-expressions-analysis.json: $$(jq '.summary.total_required_tags' docs/analysis/expressions/required-expressions-analysis.json) required tags analyzed"

# Extract composite tag dependencies from ExifTool
docs/analysis/expressions/composite-dependencies.json:
	@echo "📊 Extracting composite tag dependencies..."
	@./scripts/composite-dependencies.sh

# Analyze expressions used by required tags
docs/analysis/expressions/required-expressions-analysis.json: docs/analysis/expressions/composite-dependencies.json
	@echo "🔍 Analyzing required tag expressions..."
	@mkdir -p docs/analysis/expressions
	@python3 scripts/analyze-required-expressions.py > docs/analysis/expressions/required-expressions-analysis.json 2>docs/analysis/expressions/analysis.stderr
	@echo "   Found $$(jq '.expressions.ValueConv.unique_count' docs/analysis/expressions/required-expressions-analysis.json) unique ValueConv expressions"
	@echo "   Found $$(jq '.expressions.PrintConv.unique_count' docs/analysis/expressions/required-expressions-analysis.json) unique PrintConv expressions"

# Force regeneration of expression analysis files
expression-analysis-force:
	@rm -f docs/analysis/expressions/composite-dependencies.json docs/analysis/expressions/required-expressions-analysis.json
	@$(MAKE) expression-analysis

# Set up local Perl environment and install cpanminus
perl-setup:
	@echo "Setting up local Perl environment..."
	@if [ ! -f "$$HOME/perl5/bin/cpanm" ]; then \
		echo "Installing cpanminus locally..."; \
		curl -L http://cpanmin.us | perl - -l ~/perl5 App::cpanminus local::lib; \
	fi
	@echo "Setting up local::lib..."
	@eval $$(perl -I ~/perl5/lib/perl5/ -Mlocal::lib)

# Install Perl dependencies using cpanminus
perl-deps: perl-setup
	@echo "Installing Perl dependencies from cpanfile..."
	@eval $$(perl -I ~/perl5/lib/perl5/ -Mlocal::lib) && ~/perl5/bin/cpanm --installdeps .

# Upgrade to latest versions (requires: cargo install cargo-edit)
upgrade: upgrade-gha check-deps
	cargo upgrade --incompatible

upgrade-gha:
	pinact run -u || { echo "pinact not found. Install with: go install github.com/suzuki-shunsuke/pinact/v3/cmd/pinact@latest"; exit 1; }

# Security audit for vulnerabilities in dependencies (requires: cargo install cargo-audit)
audit: check-deps
	cargo audit

# All tests including unit, integration, codegen, and compatibility tests.
# `test` already runs the ExifTool compatibility gate
# (tests/exiftool_compatibility_tests.rs); `compat-test` stays a standalone
# target for running the gate alone.
# Use the committed compatibility snapshots; generating missing snapshots is a
# source-changing preparation step.
tests: codegen-test test test-mime-compat binary-compat-test

# Validate the checkout without rewriting tracked source files.
verify: audit check tests build
	@echo "✅ verify successful 🥳"

# Every PhotoStructure repo exposes `make preflight`: run everything that should
# pass before cutting a release. Here that means updating dependencies and
# generated sources, applying automatic fixes, generating any missing
# compatibility snapshots, then running the non-mutating validation gate.
# Recursive make calls keep this order even when the caller enables parallelism.
preflight:
	@$(MAKE) --no-print-directory clean-all
	@$(MAKE) --no-print-directory upgrade
	@$(MAKE) --no-print-directory perl-deps
	@$(MAKE) --no-print-directory codegen
	@$(MAKE) --no-print-directory fix
	@$(MAKE) --no-print-directory compat-gen
	@$(MAKE) --no-print-directory verify
	@echo "✅ release preparation successful 🥳"

# Generate ExifTool JSON reference data for compatibility testing (only missing files)
compat-gen:
	./tools/generate_exiftool_json.sh

# Force regenerate all ExifTool JSON reference data
compat-gen-force:
	./tools/generate_exiftool_json.sh --force

# Rescan the corpus and rewrite config/compat_fixtures.json (paths, SHA-256, FileType).
# Run it after adding or changing a corpus file, before make compat-gen.
compat-manifest:
	./tools/generate_exiftool_json.sh --manifest

# Run ExifTool compatibility tests
compat-test:
	cargo test --test exiftool_compatibility_tests --features integration-tests -- --nocapture

# Run ExifTool compatibility tests with custom tag filtering
# Usage: TAGS_FILTER="Composite:Lens,EXIF:Make" make compat-tags
# Usage: make compat-tags TAGS_FILTER="Composite:Duration"
compat-tags:
	@if [ -z "$(TAGS_FILTER)" ]; then \
		echo "Error: TAGS_FILTER must be set. Example: TAGS_FILTER=\"Composite:Lens,EXIF:Make\" make compat-tags"; \
		exit 1; \
	fi
	@echo "Running compatibility tests with tag filter: $(TAGS_FILTER)"
	TAGS_FILTER="$(TAGS_FILTER)" cargo test --test exiftool_compatibility_tests --features integration-tests -- --nocapture

# Run MIME type compatibility tests
test-mime-compat:
	@echo "Running MIME type compatibility tests..."
	cargo test --test mime_type_compatibility_tests --features integration-tests -- --nocapture

# Run comprehensive binary extraction compatibility tests
binary-compat-test: build
	@echo "Running comprehensive binary extraction compatibility tests..."
	@echo "⏱️  Note: This test processes 380+ files"
	cargo test --test binary_extraction_comprehensive --features integration-tests -- --nocapture --ignored

# Compare exif-oxide output with ExifTool using the Rust comparison tool
# Usage: make cmp FILE=image.jpg [ARGS="-g EXIF:"]
# Examples:
#   make cmp FILE=image.jpg
#   make cmp FILE=image.jpg ARGS="-g File:"
# compare-with-exiftool runs the exif-oxide binary next to it, so build that first.
cmp:
	@if [ -z "$(FILE)" ]; then echo 'Usage: make cmp FILE=image.jpg [ARGS="-g EXIF:"]'; exit 1; fi
	@cargo build --bin exif-oxide
	@cargo run --bin compare-with-exiftool -- "$(FILE)" $(ARGS)

# Test binary extraction for a specific file (for debugging)
# Usage: make binary-test-file FILE=test-images/nikon/d850.nef
binary-test-file: build
	@if [ -z "$(FILE)" ]; then \
		echo "Usage: make binary-test-file FILE=path/to/image.ext"; \
		echo "Examples:"; \
		echo "  make binary-test-file FILE=test-images/nikon/d850.nef"; \
		echo "  make binary-test-file FILE=test-images/sony/sony_a7c_ii_02.arw"; \
		echo "  make binary-test-file FILE=test-images/canon/5d_mark_iv.cr2"; \
		exit 1; \
	fi
	@echo "🔍 Testing binary extraction for specific file: $(FILE)"
	BINARY_TEST_FILE=$(FILE) cargo test --test binary_extraction_comprehensive test_specific_binary_extraction --features integration-tests -- --nocapture

# Generate reference data and run compatibility tests
compat: compat-gen compat-test test-mime-compat

compat-force: compat-gen-force compat-test test-mime-compat

# Run all compatibility tests including binary extraction
compat-full: compat binary-compat-test

# Fetch test-images from backblaze b2
pull-test-images:
	@echo "Pulling test images from Backblaze B2..."
	b2 sync --delete --replaceNewer b2://exif-oxide-test-images/ test-images/

push-test-images:
	@echo "Pushing test images to Backblaze B2..."
	b2 sync --replaceNewer test-images/ b2://exif-oxide-test-images/



# Show available make targets
help:
	@echo "exif-oxide Makefile targets:"
	@echo ""
	@echo "Default:"
	@echo "  make               - Build the project (same as 'make build')"
	@echo "  make build         - Build the project in release mode"
	@echo ""
	@echo "Setup:"
	@echo "  make check-deps    - Check for required external tools (jq, yamllint, etc.)"
	@echo ""
	@echo "Development:"
	@echo "  make check         - Run all checks without modifying (for CI)"
	@echo "  make fmt           - Format code"
	@echo "  make lint          - Run clippy linter"
	@echo "  make yamllint      - Run yamllint on YAML files"
	@echo "  make unit-test     - Run unit tests only (fast)"
	@echo "  make test          - Run all tests including integration tests"
	@echo "  make t             - Alias for 'make test'"
	@echo "  make fix           - Fix formatting and auto-fixable issues"
	@echo "  make build         - Build in release mode"
	@echo "  make install       - Install the binary locally"
	@echo "  make doc           - Generate and open documentation"
	@echo "  make verify        - Validate without rewriting tracked source files"
	@echo ""
	@echo "Code Generation:"
	@echo "  make codegen       - Generate all code from ExifTool"
	@echo "  make codegen-test  - Run codegen tests"
	@echo "  make sync          - Extract all ExifTool algorithms and regenerate code"
	@echo "  make check-perl    - Check Perl files for syntax errors"
	@echo ""
	@echo "Cleaning:"
	@echo "  make clean         - Clean build artifacts (cargo clean)"
	@echo "  make clean-generated - Clean generated code (requires regeneration)"
	@echo "  make clean-all     - Clean everything (build + generated)"
	@echo ""
	@echo "Maintenance:"
	@echo "  make upgrade-gha   - Upgrade GitHub Actions to latest versions"
	@echo "  make upgrade       - Upgrade to latest dependency versions"
	@echo "  make perl-setup    - Set up local Perl environment"
	@echo "  make perl-deps     - Install Perl dependencies"
	@echo "  make audit         - Security audit for vulnerabilities"
	@echo "  make preflight     - Upgrade, regenerate, fix, and validate for release"
	@echo ""
	@echo "Testing:"
	@echo "  make tests         - Run all tests including unit, integration, codegen, and compatibility"
	@echo "  make compat        - Run compatibility tests"
	@echo "  make compat-gen    - Generate missing ExifTool JSON reference files"
	@echo "  make compat-gen-force - Force regenerate all ExifTool JSON reference files"
	@echo "  make compat-test   - Run ExifTool compatibility tests"
	@echo "  make compat-force  - Force regenerate and run compatibility tests"
	@echo "  make test-mime-compat - Run MIME type compatibility tests"
	@echo "  make binary-compat-test - Run comprehensive binary extraction tests"
	@echo "  make binary-test-file FILE=path - Test binary extraction for specific file (debugging)"
	@echo "  make cmp FILE=path [ARGS=\"-g EXIF:\"] - Compare exif-oxide output with ExifTool (every key by default, ARGS=--supported for supported tags only)"
	@echo "  make compat-full   - Run all compatibility tests including binary extraction"
