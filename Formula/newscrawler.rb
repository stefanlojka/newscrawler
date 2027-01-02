# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v1.0.0/newscrawler-aarch64-apple-darwin.tar.gz"
      sha256 "3e5badc43657761c654eab2088df6ead5ab60e82d7888a733907a22b036b1f73"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v1.0.0/newscrawler-x86_64-apple-darwin.tar.gz"
      sha256 "00978cb83589d7df7347250a0488bb285965b4355713295629ce8ab184459f76"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v1.0.0/newscrawler-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "add4a9a1646f484f262611738965466ac196e1a37ccc9c1e4f1c2a3bd0bef5dd"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v1.0.0/newscrawler-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "1f64a558153fedf95fe4fe38ecbbeb96e935faf5df3a7a0090be35323b95a10f"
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
