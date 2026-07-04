# deepscrape

> **AI駆動のCLIツール — Webサイトをコマンドラインインターフェースに変える。**

**deepscrape** は、Webコンテンツを構造化データにスクレイピング、クロール、抽出、変換する高速なCLIツールです。

## クイックスタート

```bash
git clone https://github.com/RootBugs/deepscrape.git
cd deepscrape
cargo build --release
./target/release/deepscrape
```

## 使用方法

```bash
# Webサイトを2階層までクロール
deepscrape crawl https://example.com --depth 2

# ページから全てのPDFをダウンロード
deepscrape download https://example.com/docs

# コンテンツをマークダウンとして抽出
deepscrape extract https://example.com/article
```

## ライセンス

MIT
