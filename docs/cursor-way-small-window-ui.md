# cursor way 小窗 UI 规范

适用窗口：`322 x 652` 竖向桌面小窗。

## 尺寸

- 标题栏：30px
- 页面内边距：左右 14px，上 10px，下 8px
- 卡片间距：10px
- 卡片内边距：12px
- 主要按钮高度：38px
- 常规按钮/输入框高度：28px
- 底部操作按钮高度：24px

## 字体

- 标题栏：12px / 14px，500
- 区块标题：13px / 18px，600
- 正文：12px / 18px
- 辅助文字：11px / 16-22px
- 标签/状态：10px / 13-14px
- 数字：使用 `--font-num`，用量 15px，三列统计 19px

## 圆角

- 标题栏按钮：4px
- 输入框/小按钮：6px
- 统计框/模型下拉/提示：8px
- 主卡片/主要按钮：10px

## 颜色

- 背景：`--cw-bg`
- 标题栏：`--cw-titlebar`
- 卡片：`--cw-panel`
- 控件背景：`--cw-control`
- 边框：`--cw-border` / `--cw-border-strong`
- 主文字：`--cw-text`
- 次级文字：`--cw-text-muted`
- 主色：`--cw-accent`
- 危险按钮：`--cw-danger-bg` / `--cw-danger`

## 弹窗

- 最大宽度：294px
- 遮罩：黑色 65% + 2px blur
- 弹窗圆角：10px
- 标题：14px / 20px
- 内容：12px / 20px
- 动画：220ms 轻量 scale + translateY
