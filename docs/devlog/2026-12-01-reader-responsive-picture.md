# README 响应式图片

## 现象与原因

`rolldown/rolldown` 的 `6448f0c` README 在居中的链接内使用了以下结构。深色条件选择白色字的 `rolldown-light.svg`，浅色条件和回退 `img` 使用近黑色字的 `rolldown-dark.svg`。GitHub 的该版本渲染页保留两条媒体条件及 `height="60"`，并把地址改写为各自的 Camo URL。[README](https://raw.githubusercontent.com/rolldown/rolldown/6448f0c/README.md) · [GitHub 渲染页](https://github.com/rolldown/rolldown/blob/6448f0c/README.md)

```html
<p align="center">
  <a href="https://rolldown.rs">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://rolldown.rs/rolldown-light.svg">
      <source media="(prefers-color-scheme: light)" srcset="https://rolldown.rs/rolldown-dark.svg">
      <img alt="rolldown logo" src="https://rolldown.rs/rolldown-dark.svg" height="60">
    </picture>
  </a>
</p>
```

两幅公开 SVG 都只声明 `viewBox="0 0 177 15"`。原 Reader 忽略 `source`，所以深色背景仍显示近黑色回退图。尺寸逻辑又把 60px 高度钳为 15px，得出 177px 宽。按声明高度与固有比例得出 `60 × 177 ÷ 15 = 708` CSS px，栏宽不足时整体等比缩小。负责人提供的两幅对照图呈现了这两个差异。[白字 SVG](https://rolldown.rs/rolldown-light.svg) · [深字 SVG](https://rolldown.rs/rolldown-dark.svg)

Chromium 用相同 markup 和公开 SVG 字节复测。800px 栏内两种主题的元素均为 708 × 60 CSS px，深色样本取得白色字形像素，浅色样本取得 `#08060D` 字形像素。400px 栏内图片元素宽度收进 400px。Reader 用等比缩小的图片框参与布局，沿用正文窄栏的排版规则。

## 实现与验证范围

- 当前 Reader 解析器直接读取该公开 README，在两种主题下选择预期 URL。独立解码探针用同一公开 SVG 字节调用生产解码入口。在 1.5× 设备密度和 708px 显示宽度下，两幅图均生成 1062 × 90 像素，保留 177 × 15 的固有尺寸信息，并各检出 47,813 个预期字色实心像素与 39,685 个全透明像素。
- 显式 SVG 尺寸可以放大。若现有最终像素不足，Reader 按逻辑图片框和设备比例请求更高分辨率的最终图网格。合成回归使用同样的 `177:15` 比例和 `height="60"`，覆盖媒体选择、窄栏、原生栅格尺寸、小徽章、失败静默及缓存变体。原生正式页面的最终视觉验收在 main 上进行。

## 本地检查

- `node scripts/verify.mjs -- cargo fmt --all -- --check` 通过，记录 `850ff443-1bf8-408d-9cbb-3669bf989d36`。
- `node scripts/verify.mjs -- cargo test --locked --bin githux responsive_picture` 两项通过，记录 `17b60153-733d-4fd7-8f0a-c103e68b00a3`。构建槽等待 26 分 18 秒，命令执行 1 分 30 秒。测试使用实际解码器、缓存 provider 和 GPUI 测试平台。

首轮 Linux CI 的两项新回归通过。旧的 HTML 安全测试在调试输出中搜索 `fallback`，新模型字段名触发了该断言。测试现在从 `DocText` 验证 iframe 的回退内容没有进入正文，保留对处理器属性的断言。[首轮 CI](https://github.com/nocpiun/githux/actions/runs/46608248791)

同步 `d5a285f` 后，格式检查通过，记录 `36d5ec8c-0602-4719-bb7f-edd9b87b2dcf`。`node scripts/verify.mjs -- cargo test --locked --bin githux -- responsive_picture scripts_handlers_and_frames` 三项全通过，记录 `48a360df-d706-40b4-a827-8560b3097ea1`。构建槽等待约 12 分 30 秒，命令执行约 1 分 23 秒。

阅读器当前行为见 [README 图片](../reader-images.md)。
