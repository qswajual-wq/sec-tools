# sec-tools

Bộ công cụ CLI viết bằng Rust. Mỗi tool nằm trong `tools/<tên>`.

## zipsort

Đếm số ảnh trong từng file zip và chia các zip vào các folder sao cho
tổng ảnh mỗi folder không vượt quá giới hạn (mặc định 300).

```sh
# Đếm ảnh trong từng zip (nhận file hoặc thư mục chứa zip)
zipsort count ./zips
zipsort count a.zip b.zip

# Xem kế hoạch chia folder, chưa di chuyển gì
zipsort pack ./zips --out ./sorted --dry-run

# Di chuyển thật, tối đa 300 ảnh mỗi folder
zipsort pack ./zips --out ./sorted

# Đổi giới hạn và tên folder
zipsort pack ./zips --out ./sorted --max 500 --prefix lot
```

Kết quả: `sorted/batch_001`, `sorted/batch_002`, ... Mỗi folder chứa các zip
với tổng ảnh ≤ `--max`. Zip nào một mình đã vượt `--max` sẽ được đặt riêng
một folder và in cảnh báo (tool không tách nội dung zip).

Ảnh được nhận diện theo đuôi file: jpg, jpeg, png, gif, bmp, webp, tif, tiff,
heic, heif, avif, svg (không phân biệt hoa thường). Bỏ qua `__MACOSX/` và
file `._*`.

## Cài đặt

### Cách 1: không cần Rust (Linux / macOS)

Tải binary dựng sẵn từ GitHub Releases:

```sh
curl -fsSL https://raw.githubusercontent.com/qswajual-wq/sec-tools/main/scripts/install.sh | sh
```

Binary được đặt vào `~/.local/bin/zipsort`. Đổi chỗ bằng `BIN_DIR=/usr/local/bin`,
chọn phiên bản bằng `VERSION=v0.1.0`. Windows: tải file `zipsort-x86_64-pc-windows-msvc.zip`
trong trang Releases.

### Cách 2: có Rust trên máy

```sh
cargo install --git https://github.com/qswajual-wq/sec-tools.git zipsort
```

Binary nằm ở `~/.cargo/bin/zipsort`.

## Phát hành phiên bản mới

CI tự build cho Linux (x64, arm64), macOS (Intel, Apple Silicon) và Windows x64
khi push tag dạng `v*`:

```sh
git tag v0.1.0
git push origin v0.1.0
```

## Phát triển

```sh
cargo build --release -p zipsort
cargo test --workspace
cargo clippy --workspace -- -D warnings
```
