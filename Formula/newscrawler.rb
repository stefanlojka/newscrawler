# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.1/newscrawler-aarch64-apple-darwin.tar.gz"
      sha256 "b594a2dac9aaba0b6b6cdd1b9ba01e4de304cf71636f07d51200312b49bc0bc0"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.1/newscrawler-x86_64-apple-darwin.tar.gz"
      sha256 "06198ad6087407f3edd91159365d150036e9ced4c0391a832988409546954089"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.1/newscrawler-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "05b9e8558d0ce327fd254d3a5e900fa75aec6205d174988d4aad73e12901416a"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.1/newscrawler-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "fb9811a6302f1df7621824e8cf5ff363e2a70b85e7967c2bd78f76b4b45f9e98"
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
