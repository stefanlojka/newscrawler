# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.3/newscrawler-aarch64-apple-darwin.tar.gz"
      sha256 "8b1cb79a7fab9e10429227e4441825d49691a34d2ee392266ac67e6c934c8749"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.3/newscrawler-x86_64-apple-darwin.tar.gz"
      sha256 "3034dc02656848f863b55a7a816fdc7bb54c0c502987fe8a912a523ac3c5df5e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.3/newscrawler-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "dd51465d3d5724b47c6909856458a82f7dfb3b763f927fdbd192e98ef42029c3"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.3/newscrawler-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "a2fce0643f687e430372092729d120ff540b9ca9233e6dbddc806a9e3ec95ea9"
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
