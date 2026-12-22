# 开发与测试

[项目首页](../README.md) · [贡献指南](../CONTRIBUTING.md) · [接口说明](api.md)

在装有 Git、Docker 和 Compose 的环境中，进入项目根目录。依赖安装、编译、数据库迁移、FFmpeg、测试和接口检查均在 Linux 容器中运行。常规验证无需真实语音服务，也不依赖正在使用的书库。

## 接口类型

同时修改 [OpenAPI 定义](../api/openapi.yaml) 和 Rust 处理器。定义文件采用兼容 YAML 的 JSON 语法。用以下命令在独立的 Node 依赖卷中生成[网页类型](../web/src/api/schema.ts)，把生成结果一起提交。该命令会写入当前工作目录。

```sh
docker compose -p taleshelf-types --env-file .env.example -f compose.test.yaml \
  --profile tools run --rm -T web-toolchain sh -ec \
  'npm ci && npm run api:generate && npm run api:check && npm run typecheck'
```

标签或操作编号变化时，同步更新[中文离线索引](api.md#离线接口索引)。页面从 `info.license.identifier` 读取许可标识，从 [NOTICE](../NOTICE) 和 [LICENSE](../LICENSE) 读取原文。请同步 Rust 和 npm 元数据，保留第三方许可。

## 完整检查

只在受信任的机器和代码上执行。检查程序通过套接字控制 Docker。它按 Git 索引选择文件，读取工作目录中的当前内容。新文件先 `git add` 或 `git add -N`，删除文件也要先暂存。索引中存在但工作目录缺失的文件会触发失败。

```sh
docker run --rm \
  -v /var/run/docker.sock:/var/run/docker.sock \
  -v "$PWD:/source:ro" -e CI_SOURCE="$PWD" \
  -v "$(git rev-parse --path-format=absolute --git-common-dir):/repo-git:ro" \
  -e CI_GIT_COMMON="$(git rev-parse --path-format=absolute --git-common-dir)" \
  -e CI_GIT_DIR="$(git rev-parse --absolute-git-dir)" \
  docker:27.5.1-cli sh /source/ci/run.sh all
```

可将最后的 `all` 改为一个检查组。

| 分组 | 内容 |
| --- | --- |
| `rust` | 格式、编译检查、Clippy、测试、合成样例导出、仓库和部署检查 |
| `web` | 前端约束与反例、接口漂移、类型、单元测试、生产构建及打包的许可文件 |
| `contract` | Rust 响应与 OpenAPI、示例、摘要、标签、Cookie、CSRF、版本头、网页和接口许可一致性 |
| `smoke` | 临时 HTTPS 环境、登录、[模拟语音服务](../tests/mock-tts/README.md)、合成音频和转写 |

检查结束后自动删除临时项目及卷。可用 `-e CI_CACHE_NAME=自定义名称` 指定专属 Cargo 缓存卷，名称请使用 Docker 允许的字符，例如 `taleshelf-ci-cache`。机器繁忙时，在命令的 CLI 镜像名前加 `-e CARGO_BUILD_JOBS=1 -e RUST_TEST_THREADS=4`，避免并行进行多个发布构建。Docker 也能复用镜像层。

Rust 组检查渲染后的 NAS 配置和模拟存储故障。实际设备的磁盘 UUID、权限、重启和局域网可达性请在[目标环境](nas-lan.md)验证。

## 其他场景

- [浏览器测试](../tests/browser/README.md)独立于上述四组检查。使用虚构账号，截图、会话、补丁、视频和日志保留在私有目录。Docker 地址池耗尽时可为临时冒烟网络指定未使用的私有子网 `CI_SMOKE_NETWORK_SUBNET`。
- [时间轴对照测试](../tests/reference/alignment/README.md)使用固定样例和在内存中生成的朗读数据，无需真人录音或其他编译器。
