# Written by .github/formula.sh for each release.
class Newscrawler < Formula
  desc "News reader and web crawler for the command-line"
  homepage "https://github.com/stefanlojka/newscrawler"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.0/newscrawler-aarch64-apple-darwin.tar.gz"
      sha256 "0827a8c7c11248e1e844bc4a1126c5dc231ee5d21833057472fb3b8d02308c40"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.0/newscrawler-x86_64-apple-darwin.tar.gz"
      sha256 "c0a50ccba0759f5bbce1fd9ed7d4ddd3950ac7b666d5e923b6708a3803a2b2e8"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.0/newscrawler-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "82535a146c4d5abf589c4d42dd20755ccc1435c75be78fae165c4beff7d44bda"
    end
    on_intel do
      url "https://github.com/stefanlojka/newscrawler/releases/download/v0.9.0/newscrawler-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "1698a3a34ef251bcfba6d68c314fe0d3ce30a1aead24ce2afc85dc417b678a6c"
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
