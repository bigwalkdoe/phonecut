class Phonecut < Formula
  desc "Token-efficient mobile control MCP server and CLI for AI coding agents"
  homepage "https://github.com/bigwalkdoe/phonecut"
  version "0.4.0"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/bigwalkdoe/phonecut/releases/download/v#{version}/phonecut-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "5bda7d26763a452295e0eb9fd746e2cfee47e7a4f2d0764507b1b36af49b53d0"
    else
      url "https://github.com/bigwalkdoe/phonecut/releases/download/v#{version}/phonecut-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "c3729953a9719fba8b358685f5ba1274e6adfb10ad97c596593f65619cf74922"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/bigwalkdoe/phonecut/releases/download/v#{version}/phonecut-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "d40bd9e717d9cc81e22b0bd723eaa5f1f4a3f561aa12a54f71d6d8a5ca403e77"
    else
      url "https://github.com/bigwalkdoe/phonecut/releases/download/v#{version}/phonecut-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "2d28ea3721ed45564045b47cb33bbf1246a257aed55cecc6e5a143c1f351e078"
    end
  end

  def install
    bin.install "phonecut"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/phonecut --version")
  end
end
