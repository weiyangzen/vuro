# SPDX-License-Identifier: Apache-2.0
# Homebrew formula template for the Ring-0 unified Vuro v1.5 CLI (<8 MiB).
# Release automation substitutes the platform SHA-256 digests during tag publish.

class Vuro < Formula
  desc "Unified Ring-0 Vuro v1.5 compiler, <15ms linear contract checker, and Wasm32/WGSL/N-API builder"
  homepage "https://vurolang.com"
  version "1.6.0"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/weiyangzen/vuro/releases/download/v1.6.0/vuro-v1.6.0-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_APPLE_DARWIN_SHA256"
    else
      url "https://github.com/weiyangzen/vuro/releases/download/v1.6.0/vuro-v1.6.0-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_X86_64_APPLE_DARWIN_SHA256"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/weiyangzen/vuro/releases/download/v1.6.0/vuro-v1.6.0-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_UNKNOWN_LINUX_GNU_SHA256"
    else
      url "https://github.com/weiyangzen/vuro/releases/download/v1.6.0/vuro-v1.6.0-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_X86_64_UNKNOWN_LINUX_GNU_SHA256"
    end
  end

  def install
    bin.install "vuro"
  end

  test do
    assert_match "vuro 1.6.0", shell_output("#{bin}/vuro version")
    (testpath / "ok.vuro").write <<~VURO
      module brew::smoke;
      fn main() -> i32 effect(pure) {
          return 42;
      }
    VURO
    assert_match "42", shell_output("#{bin}/vuro run #{testpath}/ok.vuro")
  end
end
