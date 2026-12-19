class Phonecut < Formula
  desc "Token-efficient mobile control MCP server and CLI for AI coding agents"
  homepage "https://github.com/bigwalkdoe/phonecut"
  version "0.5.0"
  if OS.mac?
    if Hardware::CPU.arm?
      url "https://github.com/bigwalkdoe/phonecut/releases/download/v0.5.0/phonecut-v0.5.0-aarch64-apple-darwin.tar.gz"
      sha256 "83f3ea7369eced63d449b40184837d02962c6ccabc739de4e51075c6097d18be"
    end
    if Hardware::CPU.intel?
      url "https://github.com/bigwalkdoe/phonecut/releases/download/v0.5.0/phonecut-v0.5.0-x86_64-apple-darwin.tar.gz"
      sha256 "09d099673fbb2d1e3b07d8900a56e255085620b78c5ccd31407e6a4531d53e5e"
    end
  end
  if OS.linux? && Hardware::CPU.intel?
    url "https://github.com/bigwalkdoe/phonecut/releases/download/v0.5.0/phonecut-v0.5.0-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "d83557743f51fe00ff0bfdfe5bcfa2314a930d0f19d583709fb36e3f978c0b55"
  end
  if OS.linux? && Hardware::CPU.arm?
    url "https://github.com/bigwalkdoe/phonecut/releases/download/v0.5.0/phonecut-v0.5.0-aarch64-unknown-linux-gnu.tar.gz"
    sha256 "9fc9390ba572e8e8c9df8adb5572df7cfc7e194ab43ca0df04b01ce1a2adfdbd"
  end
  license "Apache-2.0"

  def install
    bin.install "phonecut"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/phonecut --version")
  end
end
