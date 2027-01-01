# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.8.0/newscrawler-aarch64-apple-darwin.tar.gz"
      sha256 "d4daefa51789ca23d7ede52cbd902d9c5e97708ec5520922fdaf65860846e045"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.8.0/newscrawler-x86_64-apple-darwin.tar.gz"
      sha256 "ba0245db66d4a4f92dad9c24bbff1757b40b9da9679d27dba0f5b972bfcc8147"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.8.0/newscrawler-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "a219dae14af862375f394e4b73a7989b533b0f7e5f42ffde712b3fe4f65b556e"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.8.0/newscrawler-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "059adebbce6bc42d28a50889507742ae78c660435e2468ffc44a5be89e9d7195"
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
