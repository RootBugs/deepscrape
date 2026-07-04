# deepscrape

> **AI驱动的CLI工具 — 将网站转变为命令行界面。**

**deepscrape** 是一款极速的CLI工具，可以抓取、爬取、提取和转换网页内容为结构化数据。

## 快速开始

```bash
git clone https://github.com/RootBugs/deepscrape.git
cd deepscrape
cargo build --release
./target/release/deepscrape
```

## 使用示例

```bash
# 爬取网站2层深度
deepscrape crawl https://example.com --depth 2

# 下载页面中所有PDF
deepscrape download https://example.com/docs

# 提取内容为Markdown
deepscrape extract https://example.com/article
```

## 许可证

MIT
