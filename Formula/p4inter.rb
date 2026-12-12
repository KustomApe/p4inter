class P4inter < Formula
  desc "Pen-tablet screen annotation tool for screen recording on macOS"
  homepage "https://github.com/KustomApe/p4inter"
  url "git@github.com:KustomApe/p4inter.git",
      using:    :git,
      tag:      "v2.0.0",
      revision: "393b056ac8f8a7328ecc6cc07f5e1dd33d9438ed"
  head "git@github.com:KustomApe/p4inter.git", using: :git, branch: "master"

  depends_on "rust" => :build
  depends_on :macos

  def install
    ENV["OUT_DIR"] = prefix.to_s
    system "./scripts/build-app.sh"

    (bin/"p4inter").write <<~SH
      #!/bin/sh
      exec /usr/bin/open "#{opt_prefix}/P4inter.app" "$@"
    SH
  end

  service do
    run [opt_prefix/"P4inter.app/Contents/MacOS/P4inter"]
    keep_alive false
  end

  def caveats
    <<~EOS
      起動: p4inter
      ログイン時に自動起動: brew services start p4inter
      Launchpad / Spotlight から起動したい場合:
        ln -sfn "#{opt_prefix}/P4inter.app" /Applications/P4inter.app

      拡大鏡・範囲ズームには「画面収録」の権限が必要です。
      アドホック署名のため、更新（brew upgrade）のたびに
      システム設定 › プライバシーとセキュリティ › 画面とシステムオーディオ録音 で
      P4inter をいったん削除してから許可し直してください。
    EOS
  end

  test do
    assert_predicate prefix/"P4inter.app/Contents/MacOS/P4inter", :executable?
    system "/usr/bin/codesign", "--verify", prefix/"P4inter.app"
  end
end
