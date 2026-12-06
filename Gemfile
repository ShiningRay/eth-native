# frozen_string_literal: true

source "https://rubygems.org"

gemspec

# Fixed reference implementation for differential testing (see PLAN.md M1);
# excluded via `bundle config set --local without reference` in the
# dual-backend CI matrix to prove the gem works without eth installed.
group :reference do
  gem "eth", "0.5.18"
  gem "benchmark-ips", "~> 2.14"
end
