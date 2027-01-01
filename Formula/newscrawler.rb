# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.2/newscrawler-aarch64-apple-darwin.tar.gz"
      sha256 "ef81b2c3dd3559d0de944cbaaf543b72148380f7f060523b7027d25cd755d9ea"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.2/newscrawler-x86_64-apple-darwin.tar.gz"
      sha256 "c1958489f9e9a56c9bd3b04bb9081db3311384e3b4b558e1d000bd4254583055"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.2/newscrawler-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "2979e78919fb6db42212fa64363d8d9a916dbf1f2b17ae3692eb6c6703b6bc01"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.2/newscrawler-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "7709e39a11700ed7016be7ef9ab3d4d6792eecd4222ef5dd6857cd34b39e8abe"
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
