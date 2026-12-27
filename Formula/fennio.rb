# Written by `cargo xtask dist` for each release. Do not edit.
#
# Nothing is released yet, so the checksums below are placeholders. The first
# release replaces this file.
class Fennio < Formula
  desc "File tools for AI agents"
  homepage "https://fennio.dev"
  version "0.1.0"
  license "MIT"

  depends_on :macos

  on_arm do
    url "https://github.com/prvnbist/fennio/releases/download/v0.1.0/fennio-aarch64-apple-darwin.tar.gz"
    sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  end
  on_intel do
    url "https://github.com/prvnbist/fennio/releases/download/v0.1.0/fennio-x86_64-apple-darwin.tar.gz"
    sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  end

  def install
    bin.install "fennio"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/fennio --version")
  end
end
