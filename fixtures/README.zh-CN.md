# 样本政策

[English](README.md)

版权持有人已授权 LibLivePhoto 发布[真实样本清单](real-samples/manifest.json)所列的设备原件，用于格式研究和测试。每个厂商收录一份样本，清单记录 XDRemux 源版本及每个文件的 SHA-256。第三方使用遵循 [XDRemux 研究样本许可](https://github.com/21Z121Z1/XDRemux/blob/ca2703d56c8224f4cc95ccbaefa2f49640b5caec/fixtures/LICENSE.zh-CN.md)。这些原件不随库发布包分发。

[外部样本清单](manifest.json)的测试从指定目录或本地缓存读取精确字节。该清单的下载文件及缓存留在本地，不纳入 Git 或上传为 CI 产物。Rust 测试内的合成向量是原创测试数据，使用本仓库许可证。

`bindings/` 只包含原创合成集成输入。`camera-album.jpg` 使用既有自有封面与独立构造的尾部，包含中性 ID 和不透明科学计数法 JSON。SHA256：`78c67e88f5cc0fbe35ca8ffa0892a41467951aa6ec4cd5f5e663638c3b8367d3`。它测试 C/JNI 传输和保留，不是原设备或相册互操作证据。`cargo run -p liblivephoto --example binding_fixtures -- NEW_DIRECTORY` 通过 CREATE_NEW 重建这些绑定向量。

`vivo-stream-motion.jpg` 将相同自有 JPEG/H.264 演示与独立构造的 UUID 结构、重复不透明键和中性 CameraAlbum 尾部组合。SHA256：`78c40253278409fa8818c3f6f56a81a356aa52d3c711101cca2f08d9cb8cce36`。它检验真实 C/JNI 元数据传输和字节一致性，不是原生 vivo 写入器或相册。生成器可重建六项输入，先前五项逐字节不变。公开原始样本测试独立验证两份 vivo 文件及各自全部 31 个流载荷。

获取并验证公开样本集：

```sh
cargo run --locked --manifest-path tools/xtask/Cargo.toml -- fixtures --fetch
LIBLIVEPHOTO_FIXTURE_ROOT="$PWD/fixtures/cache" cargo test -p liblivephoto --test fixtures -- --ignored
```

公开契约测试要求全部公开样本，并核对每份文件的 SHA-256。

```sh
LIBLIVEPHOTO_FIXTURE_STRICT=1 cargo test -p liblivephoto --features experimental-vendors --test vendor_conformance
```

`local_only_fixtures` 列出私有原件的哈希。完整测试通过 `LIBLIVEPHOTO_FIXTURE_ROOT` 指定目录。该目录须包含公开样本路径，以及位于 `extra/<sha256>.jpg` 的各份私有原件。缺失文件或哈希不符都会使完整测试失败。
