#!/bin/bash
# Prints the Homebrew formula of a release: .github/formula.sh 1.2.3 SHA256SUMS
set -euo pipefail
version=$1 sums=$2
sum() { grep -E "^[0-9a-f]{64}  newscrawler-$1.tar.gz$" "$sums" | cut -d' ' -f1 | grep . || { echo "no checksum for $1" >&2; exit 1; }; }
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "not a version: $version" >&2; exit 1; }
mac_arm=$(sum aarch64-apple-darwin) mac_intel=$(sum x86_64-apple-darwin)
linux_arm=$(sum aarch64-unknown-linux-gnu) linux_intel=$(sum x86_64-unknown-linux-gnu)
at="https://github.com/stefanlojka/newscrawler/releases/download/v$version/newscrawler"
cat <<END
# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "$at-aarch64-apple-darwin.tar.gz"
      sha256 "$mac_arm"
    end
    on_intel do
      url "$at-x86_64-apple-darwin.tar.gz"
      sha256 "$mac_intel"
    end
  end

  on_linux do
    on_arm do
      url "$at-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "$linux_arm"
    end
    on_intel do
      url "$at-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "$linux_intel"
    end
  end

  def install
    bin.install "newscrawler"
    pkgshare.install "licenses"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/newscrawler help")
  end
end
END
