# Written by `cargo xtask dist` for each release. Do not edit.
class Fennio < Formula
  desc "File tools for AI agents"
  homepage "https://github.com/prvnbist/fennio"
  if Hardware::CPU.arm?
    url "https://github.com/prvnbist/fennio/releases/download/v0.1.0/fennio-aarch64-apple-darwin.tar.gz"
    sha256 "1282b97b8c53783216229e456485db99c472235c8878d926d04b64b1a58b9eb6"
  else
    url "https://github.com/prvnbist/fennio/releases/download/v0.1.0/fennio-x86_64-apple-darwin.tar.gz"
    sha256 "582df9143a0cd92a8729ff86abe243f8b787b7c3d7d4520f8fe1e1f9f827ce2c"
  end
  version "0.1.0"
  license "MIT"

  depends_on :macos

  def install
    bin.install "fennio"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/fennio --version")
  end
end
