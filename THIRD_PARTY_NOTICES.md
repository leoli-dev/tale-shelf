# 第三方组件与来源

听书架的原创软件和文档采用 [MITNC-1.0](LICENSE)，参见[项目声明](NOTICE)。第三方组件保留各自的条款。下面列出主要来源。发布二进制文件或镜像时，请以实际分发的版本和文件清单为准。

## 软件与镜像

- [Cargo.lock](Cargo.lock) 固定 Rust 应用依赖，[模拟语音服务](tests/mock-tts/Cargo.lock)单独锁定依赖。包可能提供 MIT、Apache-2.0、二选一或组合条款，也可能采用 BSD、ISC、Unicode-3.0、CDLA-Permissive-2.0 等协议。请查阅 Cargo 元数据及对应包内的许可证和声明。
- [web/package-lock.json](web/package-lock.json) 固定网页依赖。React、React DOM 和 Scheduler 共用 [Meta 的 MIT 声明](web/public/licenses/React.txt)，随网页资源分发。[ci/package-lock.json](ci/package-lock.json) 记录接口契约测试工具。
- [Dockerfile](Dockerfile) 使用 eSpeak NG 和 FFmpeg 生成普通话转写探针。运行时将 Debian 的 FFmpeg 和 ffprobe 作为独立程序调用。FFmpeg 条款取决于构建选项。分发镜像前检查 `ffmpeg -L`、`/usr/share/doc/ffmpeg/copyright` 和 [FFmpeg 许可说明](https://ffmpeg.org/legal.html)，履行对应源码义务。例如，Debian 的 FFmpeg 5.1.9-0+deb12u1 构建报告 GPL-2.0-or-later。Debian、Caddy、基础镜像及其他系统包另有自己的声明。
- 应用镜像把 `LICENSE`、`NOTICE`、本说明及 `licenses/` 放在 `/usr/share/doc/taleshelf/`。网页根目录包含 `licenses/TaleShelf.txt`、`licenses/NOTICE.txt`、`licenses/React.txt` 和 `fonts/noto-serif-sc/OFL.txt`。这些文件只涵盖部分组件，完整清单还需核对实际 Rust 依赖和系统包。见[再分发说明](docs/deployment.md#再分发)。

## 语言数据

| 用途 | 来源与许可 |
| --- | --- |
| [TXT 解码](src/import/decode.rs)中的空白字符 | [Unicode 16.0 PropList](https://www.unicode.org/Public/16.0.0/ucd/PropList.txt)，采用 [Unicode License v3](licenses/Unicode-3.0.txt) |
| 普通话读音 | [pinyin 0.11.0](https://crates.io/crates/pinyin/0.11.0) 随附 [pinyin-data 0.15.0](https://github.com/mozillazg/pinyin-data/tree/v0.15.0)，两者均包含 [mozillazg 的 MIT 声明](licenses/pinyin.txt) |
| 汉字转换 | [hanconv 0.6.0](https://crates.io/crates/hanconv/0.6.0) 的 Rust 包采用 MIT，随附的 [OpenCC 词典](https://github.com/BYVoid/OpenCC)采用 [Apache-2.0](licenses/OpenCC.txt) |
| 跟读时间轴兼容 | [Rust 对齐器](src/audio/align.rs)注明参考 AudioBookMaker 的 `66c33c1` 版本。[对照样例](tests/reference/alignment/README.md)说明输出约定和 Unicode 折叠表。 |

## 外部服务与用户材料

听书架通过 HTTP 或 HTTPS 连接单独部署的服务。仓库不含外部服务器、模型权重或付费订阅。[语音工厂](https://github.com/leoli-dev/tale-shelf-speech-factory)是独立项目。两边的原创代码均采用 MITNC-1.0，分发时分别保留对应版本的许可与声明。运行在同一台机器上也要另行核对模型、录音和输出条款。

使用听书架不自动获得书籍、录音、声音、用户图片或上游输出的权利。上传或分享前请确认材料授权、说话人同意和服务条款。

## 字体与品牌图像

- 随项目分发的 **Noto Serif SC 2.003-H1** 采用 [SIL Open Font License 1.1](web/public/fonts/noto-serif-sc/OFL.txt)。源字体记录 © 2017–2024 Adobe，上游许可证还含 Google 版权声明。固定的 [Google Fonts 目录](https://github.com/google/fonts/tree/8b0a1d0f5983c89bc2b93f1b5fb55f9e252744b5/ofl/notoserifsc)包含可变 TTF 和 [Noto CJK 来源版本](https://github.com/notofonts/noto-cjk/tree/985fa52c81c1d6692ccdd82bc3656e8fb932fd89)。TTF 大小 25,125,512 字节，SHA-256 为 `050080d9255a86808f2945bffac582b31ef32bc36411ce29563b4961670c66f9`。
- `web/public/fonts/noto-serif-sc/` 下的 WOFF2 由 fontTools 4.62.1 和 Brotli 1.2.1 生成。保留 400 至 700 的可变字重，含 600。初始分组参考 [Google Fonts 网页字符范围](https://fonts.googleapis.com/css2?family=Noto+Serif+SC:wght@400..700&display=swap)（Noto Serif SC v36）。三个品牌汉字单独成组，补充分组覆盖其余源字体字符。共 134 个 WOFF2 文件、13,300,688 字节、30,928 个码点，均由书架同源提供。
- CSS 引用的 Noto Sans CJK SC 等系统字体保留原有许可。`web/public/brand/` 的 SVG、PNG 和 WebP 为听书架制作。文档封面为项目生成的插画，界面截图使用虚构书目。本说明不提供商标或第三方权利担保。
