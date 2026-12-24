# sec-tools

Bộ công cụ CLI viết bằng Rust, gói trong một lệnh duy nhất: `sec-tools`.

## Sử dụng

Gõ `sec-tools` (không tham số) để mở giao diện terminal kiểu k9s: chọn tool,
chọn hành động, điền tham số rồi nhấn Enter để chạy.

| Phím | Tác dụng |
|---|---|
| `↑` `↓` / `j` `k` | Di chuyển |
| `Enter` | Chọn / chạy |
| `Tab` | Sang ô nhập kế tiếp (trong form) |
| `Space` | Bật/tắt ô dạng công tắc (trong form) |
| `Esc` | Quay lại |
| `q` / `Ctrl-C` | Thoát (trong form chỉ `Ctrl-C`, vì `q` là ký tự nhập) |

Mỗi lần mở, giao diện tự kiểm tra bản mới nhất trên GitHub Releases (cần `curl`
và mạng). Nếu có bản mới hơn bản đang cài, một bảng hỏi "Update now?" hiện ra:

- **Yes** (`Enter` hoặc `y`): tải bản mới, thay binary đang chạy rồi mở lại giao diện.
- **No** (`n` hoặc `Esc`): bỏ qua. Nhấn `u` ở màn hình danh sách để hỏi lại.

Tự cập nhật cần `curl`, `tar` và quyền ghi vào thư mục chứa binary; nếu lỗi thì
bản đang cài được giữ nguyên. Tắt việc kiểm tra bằng biến môi trường
`SEC_TOOLS_NO_UPDATE_CHECK=1`.

Mỗi lần mở, giao diện cũng kiểm tra token đăng nhập (xem [Tool: auth](#tool-auth)).
Nếu chưa có token hoặc token đã hết hạn, việc đăng nhập bắt đầu ngay: trình duyệt
mở trang nhập PIN, xong thì giao diện mới hiện ra, góc trên ghi `User: <tên>`.
Nếu không liên lạc được server (mất mạng) thì giao diện vẫn mở bình thường. Nếu
đăng nhập thất bại, giao diện mở ở màn hình báo lỗi, nhấn `Esc` để thử lại. Bỏ qua
bước này bằng `SEC_TOOLS_NO_LOGIN_CHECK=1`. Gọi tool trực tiếp thì không kiểm tra.

Mỗi tool cũng gọi trực tiếp được, tiện cho script: `sec-tools <tool> ...`.

## Tool: zipsort

Đếm số ảnh trong từng file zip và copy các zip vào các folder sao cho
tổng ảnh mỗi folder không vượt quá giới hạn (mặc định 300).

```sh
# Đếm ảnh trong từng zip (nhận file hoặc thư mục chứa zip)
sec-tools zipsort count ./zips
sec-tools zipsort count a.zip b.zip

# Xem kế hoạch chia folder, chưa copy gì
sec-tools zipsort pack ./zips --out ./sorted --dry-run

# Copy thật, tối đa 300 ảnh mỗi folder
sec-tools zipsort pack ./zips --out ./sorted

# Đổi giới hạn và tên folder
sec-tools zipsort pack ./zips --out ./sorted --max 500 --prefix lot
```

Trong giao diện terminal, `pack` mặc định tắt "Dry run", tức là nhấn Enter sẽ
copy file zip thật. Muốn xem kế hoạch trước thì bật "Dry run" lên (Space).

`pack` copy chứ không di chuyển: file zip gốc vẫn nằm nguyên chỗ cũ, bản copy giữ
nguyên nội dung và thời gian sửa đổi. Cần đủ dung lượng đĩa cho bản copy.

Kết quả: `sorted/batch_001`, `sorted/batch_002`, ... Mỗi folder chứa các zip
với tổng ảnh ≤ `--max`. Zip nào một mình đã vượt `--max` sẽ được đặt riêng
một folder và in cảnh báo (tool không tách nội dung zip).

Ảnh được nhận diện theo đuôi file: jpg, jpeg, png, gif, bmp, webp, tif, tiff,
heic, heif, avif, svg (không phân biệt hoa thường). Bỏ qua `__MACOSX/` và
file `._*`.

## Tool: dlwatch

Chạy liên tục, theo dõi thư mục Downloads. Hễ có file `.zip` hoặc `.rar` mới tải
xong là chuyển (move) nó sang thư mục hiện tại, tức thư mục terminal đang đứng
lúc bạn chạy `sec-tools`.

```sh
# Đứng ở thư mục muốn nhận file rồi chạy. Dừng bằng Ctrl-C
cd ~/Workspace/"test test"
sec-tools dlwatch

# Tự chọn thư mục theo dõi, thư mục đích và chu kỳ kiểm tra (giây)
sec-tools dlwatch --dir ~/Downloads --to ~/Workspace/inbox --interval 5
```

Trong giao diện terminal: chọn `dlwatch` > `watch`, để trống hai ô đầu để dùng mặc
định, nhấn Enter. Màn hình hiện nhật ký trực tiếp; `Esc` dừng theo dõi và quay lại.

- **Thư mục Downloads theo hệ điều hành**: Windows lấy theo cài đặt của hệ thống (kể
  cả khi bạn đã dời Downloads sang ổ khác), Linux đọc cấu hình XDG (ví dụ máy tiếng
  Việt là `~/Tải xuống`), macOS là `~/Downloads`.
- **Chỉ file mới**: zip/rar có sẵn trong Downloads lúc bắt đầu theo dõi được giữ nguyên.
- **Chờ tải xong**: file chỉ được chuyển khi không còn file tạm của trình duyệt
  (`.crdownload`, `.part`, ...) và kích thước đứng yên qua hai lần kiểm tra.
- **Không ghi đè**: trùng tên ở thư mục đích thì thêm ` (1)`, ` (2)`, ...
- Chỉ xét file nằm trực tiếp trong Downloads, không vào thư mục con.

## Tool: auth

Đăng nhập vào api-services bằng mã PIN 6 số và lưu Bearer token trên máy.
PIN được nhập trên trang web `/login` của adz-tool, không nhập vào sec-tools.

```sh
# Mở trình duyệt, chờ đăng nhập xong rồi lưu token
sec-tools auth login

# Chỉ in link (máy không có trình duyệt), tự mở link trên chính máy này
sec-tools auth login --no-browser

# Máy ở xa (SSH): mở /login trên máy khác, copy token rồi dán vào
sec-tools auth login --paste

sec-tools auth status   # đang đăng nhập bằng user nào, token còn dùng được không
sec-tools auth logout   # huỷ token trên server và xoá khỏi máy
```

Cách hoạt động: `login` mở một cổng ngẫu nhiên trên `127.0.0.1`, mở trang
`/login?redirect_uri=http://127.0.0.1:<port>/callback&state=<ngẫu nhiên>`. Nhập PIN
xong, trang gửi form POST token về cổng đó; sec-tools chỉ nhận yêu cầu có đúng
`state` của lần đăng nhập này. Mặc định chờ 300 giây (`--timeout`).

| Biến môi trường | Tác dụng |
|---|---|
| `SEC_TOOLS_LOGIN_URL` | Địa chỉ trang đăng nhập, mặc định `https://adz-tool.vercel.app/login`; `--url` cũng đổi được. Phải là `https://` (hoặc `http://localhost` khi dev) |
| `SEC_TOOLS_API_URL` | Địa chỉ api-services, mặc định `https://api-services.hostless.app` |
| `SEC_TOOLS_CONFIG_DIR` | Thư mục chứa file token |

Token lưu ở `~/.config/sec-tools/credentials` (Windows: `%APPDATA%\sec-tools\credentials`),
chỉ chủ máy đọc được (0600). Mỗi lần đăng nhập lại, server huỷ token cũ, nên đăng
nhập ở máy thứ hai sẽ làm máy thứ nhất phải đăng nhập lại. `status` và `logout` cần `curl`.

Trong giao diện terminal, `auth login` làm màn hình đứng yên cho tới khi đăng nhập
xong hoặc hết thời gian chờ (mặc định 120 giây).

## Cài đặt

### Cách 1: không cần Rust (Linux / macOS)

Tải binary dựng sẵn từ GitHub Releases:

```sh
curl -fsSL https://raw.githubusercontent.com/qswajual-wq/sec-tools/main/scripts/install.sh | sh
```

Binary được đặt vào `~/.local/bin/sec-tools`. Đổi chỗ bằng `BIN_DIR=/usr/local/bin`,
chọn phiên bản bằng `VERSION=v0.1.0`. Windows: tải file `sec-tools-x86_64-pc-windows-msvc.zip`
trong trang Releases.

### Cách 2: có Rust trên máy

```sh
cargo install --git https://github.com/qswajual-wq/sec-tools.git sec-tools
```

Binary nằm ở `~/.cargo/bin/sec-tools`.

Gỡ cài đặt: `rm ~/.local/bin/sec-tools` (cách 1) hoặc `cargo uninstall sec-tools` (cách 2).

## Phát hành phiên bản mới

CI tự build cho Linux (x64, arm64), macOS (Intel, Apple Silicon) và Windows x64
khi push tag dạng `v*`:

```sh
git tag v0.1.0
git push origin v0.1.0
```

## Phát triển

```sh
cargo build --release -p sec-tools
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

### Thêm tool mới

1. Tạo crate thư viện trong `tools/<tên>`, ghi kết quả ra `Write` thay vì `println!`.
2. Khai báo nó trong [app/src/registry.rs](app/src/registry.rs) (tên, mô tả, các ô nhập):
   giao diện terminal tự sinh menu và form từ đó.
3. Thêm lệnh con tương ứng trong [app/src/main.rs](app/src/main.rs) nếu muốn gọi trực tiếp.
