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
| Dán (`Ctrl-Shift-V`) | Dán vào ô đang nhập (trong form) |
| `Space` | Bật/tắt ô dạng công tắc (trong form) |
| `Ctrl-O` / `F2` | Mở bảng chọn đường dẫn cho ô đang nhập (trong form, ở ô nhận thư mục hoặc file zip) |
| `d` | Đổi thư mục làm việc (ở danh sách tool / action), xem [bên dưới](#đổi-thư-mục-làm-việc) |
| `Esc` | Quay lại |
| `q` / `Ctrl-C` | Thoát (trong form chỉ `Ctrl-C`, vì `q` là ký tự nhập) |

Mỗi lần mở, giao diện tự kiểm tra bản mới nhất trên GitHub Releases (cần `curl`
và mạng). Nếu có bản mới hơn bản đang cài, một bảng hỏi "Update now?" hiện ra:

- **Yes** (`Enter` hoặc `y`): tải bản mới, thay binary đang chạy rồi mở lại giao diện.
- **No** (`n` hoặc `Esc`): bỏ qua. Nhấn `u` ở màn hình danh sách để hỏi lại.

Tự cập nhật cần `curl`, `tar` và quyền ghi vào thư mục chứa binary; nếu lỗi thì
bản đang cài được giữ nguyên. File tải về được so với mã SHA-256 mà release đăng
kèm (`<tên file>.sha256`); các release cũ chưa có file này thì bỏ qua bước so.
Thay xong, bản mới được mở ngay trong terminal đó. Tắt việc kiểm tra bằng biến môi trường
`SEC_TOOLS_NO_UPDATE_CHECK=1`.

Mỗi lần mở, giao diện cũng kiểm tra token đăng nhập (xem [Tool: auth](#tool-auth)).
Nếu chưa có token hoặc token đã hết hạn, việc đăng nhập bắt đầu ngay: trình duyệt
mở trang nhập PIN, xong thì giao diện mới hiện ra, góc trên ghi `User: <tên>`.
Nếu không liên lạc được server (mất mạng) thì giao diện vẫn mở bình thường. Nếu
đăng nhập thất bại, giao diện mở ở màn hình báo lỗi, nhấn `Esc` để thử lại. Bỏ qua
bước này bằng `SEC_TOOLS_NO_LOGIN_CHECK=1`. Gọi tool trực tiếp thì không kiểm tra.

Mỗi tool cũng gọi trực tiếp được, tiện cho script: `sec-tools <tool> ...`.

### Đổi thư mục làm việc

Dòng `Dir:` ở góc trên là thư mục app đang đứng: các đường dẫn tương đối (`.`,
`./__sort`, ...) đều tính từ đây. Nhấn `d`
ở danh sách tool hoặc action để đổi. Màn hình chia hai bên:

- **Bên phải: duyệt thư mục.** `Enter` mở thư mục con, `←`/`h`/`Backspace` lên
  thư mục cha. Chuyển tới thư mục đang đứng bằng `Enter` ở dòng `./`, hoặc `Space`
  để chuyển ngay tới thư mục đang tô sáng mà không cần mở. `s` chỉ **lưu** thư mục
  đang tô sáng vào danh sách bên trái, không chuyển và không đóng màn hình: lưu
  được nhiều thư mục liền một lúc. `.` bật/tắt thư mục ẩn. Dán một
  đường dẫn (`Ctrl-Shift-V`, nhận cả `~`) để nhảy thẳng tới đó. Trên Windows, đi
  lên từ `C:\` sẽ ra danh sách ổ đĩa.
- **Bên trái: thư mục đã lưu.** Thư mục đã chuyển tới hoặc đã lưu bằng `s` đều nằm
  ở đây, mới nhất trên cùng (tối đa 50). `Enter` để chuyển tới, `d` (hoặc `Delete`) để xoá
  khỏi danh sách; thư mục thật không bị đụng tới. Thư mục không còn tồn tại hiện
  chữ `(gone)`. Dấu `*` là thư mục đang đứng.

`Tab` chuyển qua lại hai bên, `Esc` quay lại mà không đổi gì. Danh sách lưu ở
`~/.config/sec-tools/saved-dirs` (Windows: `%APPDATA%\sec-tools\saved-dirs`),
mỗi dòng một thư mục. Mở lại `sec-tools` vẫn bắt đầu ở thư mục terminal đang đứng;
danh sách chỉ để chọn nhanh.

#### Chọn đường dẫn cho ô nhập

Bảng chọn này cũng dùng được cho mọi ô nhập đường dẫn trong form: `Input` và
`Output` và `Move to` của `manga count` / `pack`. Đứng ở ô đó (dòng ô hiện `<ctrl-o> browse`) rồi nhấn `Ctrl-O` hoặc `F2`.
Vẫn gõ hoặc dán đường dẫn vào ô như cũ được.

- Bảng mở ngay tại chỗ ô đang trỏ tới. Ô đang chứa một file zip thì file đó được
  tô sáng sẵn.
- Phím giống hệt khi đổi thư mục, chỉ khác là chọn xong thì đường dẫn được **điền
  vào ô** (đường dẫn đầy đủ) và quay về form. Thư mục làm việc (`Dir:`) không đổi.
- Ô nhận cả file zip (`Input`) thì bảng liệt kê thêm các file `.zip`; `Enter` hoặc
  `Space` trên file zip là chọn nó.
- Thư mục chọn cho ô cũng được lưu vào danh sách bên trái, dùng chung với danh
  sách đổi thư mục. File zip thì không lưu.

## Tool: manga

Các việc với file zip truyện tranh, mỗi việc là một action (trong giao diện) hay
một lệnh con (`sec-tools manga <lệnh>`):

| Action | Việc |
|---|---|
| `count` | Đếm số ảnh trong từng zip |
| `pack` | Rezip, cắt zip quá N ảnh, xếp vào các folder tối đa N ảnh; có thể upload lên ichigo.moe ngay sau đó và tải bản dịch về |
| `compare` (chỉ dòng lệnh) | Kiểm tra hai ảnh có giống nhau không |
| `dupes` | Tìm các zip và folder có ảnh đầu tiên giống nhau |
| `split` (chỉ dòng lệnh) | Chia một zip thành nhiều zip nhỏ, mỗi zip N ảnh, theo thứ tự trang |
| `rezip` (chỉ dòng lệnh) | Đưa mọi zip và folder về cùng một dạng: `{tên}.zip` chứa `{tên}/` rồi tới ảnh |
| `watch` (chỉ dòng lệnh) | Theo dõi Downloads, chuyển zip/rar mới tải xong sang một thư mục |

### count, pack: đếm ảnh, xếp zip vào các folder

`count` đếm số ảnh trong từng file zip. `pack` làm lần lượt:

1. **Rezip**: đưa mọi zip và folder ảnh trong Input về cùng một dạng, như
   [`rezip`](#rezip-đưa-mọi-zip-và-folder-về-cùng-một-dạng). Cái nào có nhiều ảnh
   hơn giới hạn (mặc định 300) thì được cắt theo thứ tự trang như `split`:
   `book_1.zip`, `book_2.zip`, … bên trong vẫn là `book/`.
2. **Xếp folder**: xếp các zip mới vào `batch_001`, `batch_002`, … trong Output
   (mặc định `./__sort`, đổi bằng `--out`) sao cho tổng
   ảnh mỗi folder không vượt quá giới hạn.
3. **Dịch** (nếu có refresh token): upload, chờ dịch, tải về, chuyển thư mục.

```sh
# Đếm ảnh trong từng zip (nhận file hoặc thư mục chứa zip)
sec-tools manga count ./zips
sec-tools manga count a.zip b.zip

# Xem kế hoạch cắt và chia folder, chưa ghi gì
sec-tools manga pack ./zips --dry-run

# Làm thật, tối đa 300 ảnh mỗi folder
sec-tools manga pack ./zips

# Đổi giới hạn và tên folder
sec-tools manga pack ./zips --max 500 --prefix lot
```

Trong giao diện terminal, `pack` mặc định tắt "Dry run", tức là nhấn Enter sẽ
tạo file zip thật. Muốn xem kế hoạch trước thì bật "Dry run" lên (Space).

Zip và folder gốc không bị đụng tới, ảnh giữ nguyên từng byte. Cần đủ dung lượng
đĩa cho các zip mới. Trong lúc chạy, chúng nằm tạm ở `<Output>/__pack_tmp`; thư mục
này tự mất khi xong. Nếu tool bị tắt ngang, lần sau nó sẽ nhắc xoá thư mục đó.

`pack` lấy **mọi folder có ảnh** nằm ngay trong Input (trừ folder ẩn và Output),
nên đừng để folder ảnh không liên quan ở đó. Zip và folder trùng tên nhau
(`a.zip` và `a/`) thì tool dừng và báo lỗi.

Ảnh được nhận diện theo đuôi file: jpg, jpeg, png, gif, bmp, webp, tif, tiff,
heic, heif, avif, svg (không phân biệt hoa thường). Bỏ qua `__MACOSX/` và
file `._*`.

#### Upload sau khi xếp

`pack` có thể upload luôn các zip vừa xếp lên [ichigo.moe](https://ichigo.moe)
để dịch (xem [Upload lên ichigo.moe](#upload-lên-ichigomoe)), lần lượt từng
batch, từng zip.

- Trong giao diện terminal: ô đầu tiên của form `pack` là **Refresh token**. Dán
  `refresh_token_cookie` của phiên đăng nhập ichigo.moe vào đó (ô này che nội
  dung, chỉ hiện số ký tự). Để trống thì `pack` chỉ xếp, không upload. Ô
  **Language** là ngôn ngữ đích, mặc định `vi`. Ô **Wait (min)** là số phút
  giữa hai batch, mặc định `62`.
  Ô **Move to** là thư mục nhận bản dịch sau khi tải về.
- Dòng lệnh: thêm `--upload` (và `--lang en`, `--wait 90`, `--move-to <thư mục>`
  nếu cần).

```sh
sec-tools manga pack ./zips --upload
```

Cookie được kiểm tra (và làm mới nếu đã hết hạn) trước khi ghi file: có lỗi thì tool
báo ngay, chưa ghi gì. Bật "Dry run" thì không upload.

Mỗi dòng tiến trình của `pack` có mốc thời gian theo giờ máy, dạng
`[ngày/tháng giờ:phút:giây]`. **Lỗi ở bước nào thì dừng ngay ở bước đó**, không
chạy tiếp, và in dòng `FAILED: ...` kèm nguyên nhân. Dòng lỗi có màu đỏ, cảnh báo
màu vàng, bước mới màu xanh dương, việc đã xong màu xanh lá (tắt màu ở dòng lệnh: đặt biến môi trường `NO_COLOR=1`). Một zip không đọc được cũng
làm `pack` dừng trước khi xếp folder.

### Upload lên ichigo.moe

Phần upload của `pack` gửi từng zip lên ichigo.moe để dịch, theo đúng cách trang
upload của họ làm: gửi file theo từng khúc, rồi chờ dịch xong, tải bản dịch về rồi mới gửi file kế
tiếp. Không còn lệnh upload riêng: upload chỉ chạy ngay sau khi `pack` xếp xong.

#### Refresh token

Chỉ cần dán `refresh_token_cookie`, tool tự lấy `access_cookie`. Cách lấy: đăng
nhập ichigo.moe trên trình duyệt, mở DevTools (F12) > Storage (Firefox) hoặc
Application (Chrome) > Cookies > `https://ichigo.moe`, copy giá trị của
`refresh_token_cookie`. Dán nguyên dòng `Cookie: ...` cũng được. Chỉ dán
`access_cookie` vẫn chạy, nhưng khi nó hết hạn thì tool không tự làm mới được.

Khi `access_cookie` hết hạn (hoặc trang trả về HTTP 401), tool gọi
`POST /auth/refresh` bằng `refresh_token_cookie` để lấy cookie mới, lưu lại rồi
chạy tiếp. Nếu không lấy được cookie mới, tool dừng ngay và nêu nguyên nhân.

Cookie được lưu lại sau khi nhập, lần sau mở form là đã điền sẵn (vẫn bị che):

- Lưu ở `~/.config/sec-tools/ichigo-cookie` (Windows: `%APPDATA%\sec-tools\ichigo-cookie`),
  chỉ chủ máy đọc được.
- Khi cookie hết hạn mà không làm mới được (không có refresh token, hoặc refresh
  token cũng hết hạn), hoặc trang từ chối nó, tool xoá bản đã lưu và ô nhập trở
  lại trống: đăng nhập lại ichigo.moe rồi dán cookie mới.
- Đổi cookie: dán cookie mới vào ô (dán sẽ thay hẳn giá trị cũ). Nhấn `Backspace`
  một lần để xoá trắng ô. Muốn xoá hẳn cookie đã lưu thì xoá file nói trên.
- Ở dòng lệnh, cookie lấy theo thứ tự: biến môi trường `ICHIGO_ACCESS_COOKIE`,
  rồi cookie đã lưu, không có thì tool hỏi.

Cookie này là chìa khoá vào tài khoản của bạn, đừng dán vào chỗ nào khác. Nó
không hiện trên màn hình và không xuất hiện trong danh sách tiến trình.

#### Nghỉ giữa hai batch

Các zip trong cùng một folder là một batch. Batch kế tiếp bắt đầu sau batch trước
ít nhất **62 phút** (1 tiếng 2 phút), **tính từ lúc batch trước bắt đầu upload**, không
phải từ lúc xong. Ví dụ batch trước upload lúc 14:00, dịch xong lúc 14:40 thì 15:02
chạy tiếp; nếu 15:10 mới xong thì chạy tiếp ngay. Đổi số phút ở ô **Wait (min)** hoặc
`--wait <số phút>`. Trong lúc chạy một batch, mỗi dòng log có kèm
thời gian còn lại, vd. `| next batch in 45 min`. Trong lúc nghỉ, tool đếm ngược số
phút còn lại trên một dòng; màn hình phải để mở cho tới khi xong hết.

#### Chuyển bản dịch sang thư mục khác

Tải xong zip nào, tool chuyển ngay zip đó vào thư mục ở ô **Move to** (hoặc
`--move-to`). Mặc định là `D:\Workspace\mn\Translated\Done\P_2` (trong WSL:
`/mnt/d/Workspace/mn/Translated/Done/P_2`) nếu máy có thư mục này; không có thì
bản dịch nằm lại trong `<Output>/translated`. Thư mục phải có sẵn: sai đường dẫn
thì tool báo lỗi trước khi ghi file. File trùng tên không bị ghi đè. Chuyển lỗi thì
tool dừng, file vừa tải vẫn còn trong `translated`.

#### Khi chạy

Mỗi zip in tiến độ upload, trạng thái dịch và mã job. Phần trăm và số ảnh đã dịch
được cập nhật tại chỗ trên một dòng (ghi ra file thì các dòng này được bỏ đi). Dịch xong, tool tự tải bản
dịch về (như bấm Download trên trang) vào `<Output>/translated/<batch>/`, tên
`<ngôn ngữ>-<tên zip>`, ví dụ `__sort/translated/batch_001/vi-naruto.zip`. File
đã có sẵn không bị ghi đè: bản mới có thêm ` (2)`. Tải lỗi thì tool dừng; bản
dịch vẫn còn trên trang upload của ichigo.moe một thời gian.

- **Ghi lại zip đã upload.** Mỗi folder có file `.ichigo-uploaded` ghi các zip
  đã upload xong.
- **Hết lượt / bị giới hạn.** Khi trang báo đã tới giới hạn upload, tool dừng và
  in còn khoảng bao nhiêu phút. Các zip chưa upload (không có trong
  `.ichigo-uploaded`) thì upload tiếp trên trang ichigo.moe.
- **Tài khoản đang bận.** Nếu tài khoản đang có file khác được xử lý (ví dụ bạn
  đang upload trên trình duyệt), tool chờ rồi tự thử lại.
- **Một zip bị từ chối** (không có ảnh, zip hỏng, có mật khẩu, quá ~350 MB)
  hoặc trang dịch lỗi: tool dừng ngay và ghi lý do, không chuyển sang zip kế tiếp.
- **Mạng chập chờn**: tool thử gửi lại khúc bị lỗi vài lần; vẫn không được thì dừng.
- **Dừng giữa chừng**: `Esc` trong giao diện, `Ctrl-C` ở dòng lệnh. Zip đang dịch
  dở vẫn tiếp tục trên server và đã được ghi là đã upload.

Cần `curl` trên máy. Tool này dùng các địa chỉ mà trang upload của ichigo.moe
đang dùng, không phải API công bố chính thức: nếu trang đổi cách làm thì tool
phải sửa theo, và việc dùng công cụ tự động là trách nhiệm của bạn với điều khoản
của trang.

### compare: hai ảnh có giống nhau không

Lệnh này chỉ có ở dòng lệnh:

```sh
sec-tools manga compare a.jpg b.png
```

| Kết quả | Nghĩa |
|---|---|
| `SAME` | Cùng một ảnh: giống từng byte, giống từng pixel, hoặc chỉ khác kích thước, định dạng, độ nén |
| `ALMOST THE SAME` | Cùng một ảnh nhưng có phần bị sửa, vd. bản gốc và bản đã dịch |
| `DIFFERENT` | Hai ảnh khác nhau |

Tool in thêm phần trăm giống nhau và phần trăm diện tích bị khác. Ảnh được so dạng
xám, nên hai ảnh chỉ khác màu sắc vẫn có thể ra `SAME`. Ảnh bị xoay, lật hoặc cắt
nhiều sẽ ra `DIFFERENT`. Đọc được jpg, png, webp, gif, bmp, tiff (không có avif, heic).

### dupes: tìm truyện bị trùng

Xem ảnh đầu tiên (số trang nhỏ nhất, vd. `1.webp`) của mọi zip và folder ảnh trong
một thư mục, kể cả các thư mục con, rồi in đường dẫn của những cái giống nhau. Chỉ
đọc, không xoá hay sửa gì.

```sh
sec-tools manga dupes                 # thư mục Done mặc định, không có thì thư mục hiện tại
sec-tools manga dupes ./truyen
```

- `DUPLICATE` (đỏ): cùng một ảnh, kể cả khi khác kích thước, định dạng, độ nén.
- `SIMILAR` (vàng): gần giống, có phần khác nhau, vd. hai bản dịch của một trang.
- Cái nào không đọc được, hoặc ảnh đầu là trang trắng, thì bỏ qua kèm cảnh báo.

Cách so ảnh giống hệt `compare`.

### split: chia zip theo số trang

Chia một file zip nhiều ảnh thành nhiều zip nhỏ, mỗi zip tối đa N ảnh (mặc định
300), **giữ đúng thứ tự trang**. Ví dụ `book.zip` có ảnh `1.png` … `1000.png`,
chia 300 ảnh mỗi zip:

```
split/book_1.zip   ->  book/1.png   … book/300.png
split/book_2.zip   ->  book/301.png … book/600.png
split/book_3.zip   ->  book/601.png … book/900.png
split/book_4.zip   ->  book/901.png … book/1000.png
```

```sh
sec-tools manga split book.zip                     # 300 ảnh mỗi zip, ra ./split
sec-tools manga split book.zip -n 200 --out ./parts
sec-tools manga split ./zips                       # chia mọi zip nằm trong ./zips
sec-tools manga split book.zip --dry-run           # chỉ xem ảnh nào vào zip nào
```

Lệnh này chỉ có ở dòng lệnh. `pack` tự cắt zip quá lớn theo cùng cách.

- **Thứ tự trang** theo số trong tên file: `2.png` đứng trước `10.png`, nên ảnh
  đặt tên `1`, `2`, … `1000` hay `page_001` … đều đúng thứ tự. Zip cuối giữ phần
  còn lại (ở ví dụ trên là 100 ảnh).
- **Cấu trúc**: `{tên zip gốc}_{số thứ tự}.zip`, bên trong là thư mục
  `{tên zip gốc}/` chứa ảnh. Số thứ tự bắt đầu từ 1. Ảnh nằm trong thư mục con của
  zip gốc vẫn được đưa vào thư mục đó, giữ nguyên tên file.
- **Ảnh giữ nguyên từng byte**: ảnh được chép thẳng từ zip gốc, không giải nén
  hay nén lại, nên chạy nhanh. File zip gốc không bị đụng tới.
- Chỉ lấy ảnh (cùng danh sách đuôi file như `count`). File khác (`.txt`, …) và
  rác của macOS (`__MACOSX/`, `._*`) bị bỏ qua, có ghi số lượng.
- **Không ghi đè**: nếu `book_1.zip` … đã có trong thư mục Output thì tool dừng
  trước khi ghi gì. Nếu hai ảnh ở hai thư mục con trùng tên (vd. `a/1.png` và
  `b/1.png`) thì tool báo lỗi, vì trong zip mới chúng nằm chung một thư mục.

### rezip: đưa mọi zip và folder về cùng một dạng

Biến từng file zip và từng folder ảnh thành `{tên}.zip`, bên trong là một thư mục
`{tên}/` chứa thẳng ảnh. `{tên}` là tên cũ của file zip hoặc folder:

```
naruto.zip  (ảnh nằm ngay ngoài)     ->  __rezip/naruto.zip    ->  naruto/1.png …
bleach.zip  (abc/xyz/1.png …)        ->  __rezip/bleach.zip    ->  bleach/1.png …
One Piece/  (folder ảnh)             ->  __rezip/One Piece.zip ->  One Piece/1.png …
```

```sh
sec-tools manga rezip .                       # mọi zip và folder ở đây, ra ./__rezip
sec-tools manga rezip ./truyen --out ./moi
sec-tools manga rezip ./truyen --dry-run      # chỉ xem sẽ tạo ra gì
```

Lệnh này chỉ có ở dòng lệnh. `pack` tự làm bước này trước khi xếp folder.

- **Input** là thư mục chứa các zip và folder cần đổi (chỉ lấy những cái nằm ngay
  trong đó, bỏ qua folder ẩn và chính thư mục Output), hoặc một file zip. Nếu thư
  mục chỉ có ảnh thì cả thư mục đó thành một zip.
- **Bản gốc không bị đụng tới**, ảnh giữ nguyên từng byte. Cần đủ dung lượng đĩa cho
  bản mới.
- **Tên ảnh đổi thành số trang**, bỏ số 0 ở đầu: `001.png`, `01.png` thành `1.png`.
  Có `_` hoặc `-` thì ưu tiên số đứng trước: `001_02.png` thành `1.png`; phía trước
  không có số thì lấy số phía sau: `page_003.jpg` thành `3.jpg`.
- **Trùng số trang là lỗi**: hai ảnh cùng ra một số (vd. `001_01` và `001_02`, hoặc
  `ch1/1.png` và `ch2/1.png`) thì tool ghi `FAILED` kèm tên hai ảnh; `pack` dừng hẳn.
- Ảnh không có số (vd. `cover.jpg`) giữ nguyên tên và nằm cuối, kèm dòng cảnh báo.
- Chỉ lấy ảnh (cùng danh sách đuôi file như `count`). Zip hay folder không có ảnh
  thì bỏ qua.
- **Không ghi đè**: zip đã có trong Output được giữ nguyên và bỏ qua, nên chạy lại
  chỉ làm thêm cái mới.
- Zip hỏng, hoặc zip và folder trùng tên nhau (`a.zip` và `a/`: folder được làm trước),
  được ghi `FAILED` kèm lý do; các cái khác vẫn làm tiếp.
- Cuối cùng, dưới dòng tổng kết, tool liệt kê lại từng zip / folder bị bỏ qua
  (`Skipped`) và bị lỗi (`FAILED`) kèm lý do.

### watch: theo dõi Downloads

Chạy liên tục, theo dõi thư mục Downloads. Hễ có file `.zip` hoặc `.rar` mới tải
xong là chuyển (move) nó sang thư mục hiện tại, tức thư mục terminal đang đứng
lúc bạn chạy `sec-tools`.

```sh
# Đứng ở thư mục muốn nhận file rồi chạy. Dừng bằng Ctrl-C
cd ~/Workspace/"test test"
sec-tools manga watch

# Tự chọn thư mục theo dõi, thư mục đích và chu kỳ kiểm tra (giây)
sec-tools manga watch --dir ~/Downloads --to ~/Workspace/inbox --interval 5
```

Lệnh này chỉ có ở dòng lệnh. Dừng bằng `Ctrl-C`.

- **Thư mục Downloads theo hệ điều hành**: Windows lấy theo cài đặt của hệ thống (kể
  cả khi bạn đã dời Downloads sang ổ khác), Linux đọc cấu hình XDG (ví dụ máy tiếng
  Việt là `~/Tải xuống`), macOS là `~/Downloads`.
- **Chỉ file mới**: zip/rar có sẵn trong Downloads lúc bắt đầu theo dõi được giữ nguyên.
- **Chờ tải xong**: file chỉ được chuyển khi không còn file tạm của trình duyệt
  (`.crdownload`, `.part`, ...) và kích thước đứng yên qua hai lần kiểm tra.
- **Không ghi đè**: trùng tên ở thư mục đích thì thêm ` (1)`, ` (2)`, ...
- Chỉ xét file nằm trực tiếp trong Downloads, không vào thư mục con.

## Tool: quiz

Ép mình học: lâu lâu một câu hỏi phủ kín màn hình và giữ bàn phím, chuột. Gõ câu
trả lời, Claude chấm; đúng thì mới dùng máy tiếp được. App đang mở vẫn chạy bên dưới.

```sh
sec-tools quiz start                           # hỏi ngẫu nhiên bộ câu hỏi có sẵn
sec-tools quiz check cauhoi.md                 # xem tool đọc được những câu nào, không khóa gì
sec-tools quiz start cauhoi.md                 # 5-10 phút một câu. Dừng bằng Ctrl-C
sec-tools quiz start cauhoi.md --now           # hỏi câu đầu ngay
sec-tools quiz start on-tap.pdf --min 10 --max 15
```

Trong giao diện: chọn `quiz` > `start` rồi `Enter`. `Esc` để dừng.

### File câu hỏi

Không đưa file nào (để trống ô Questions) thì tool dùng bộ câu hỏi có sẵn về sự cố hệ
thống phần mềm, soạn trong [resources/quiz/](resources/quiz/).

Muốn dùng câu hỏi riêng thì đưa file `.md`, `.txt` hoặc `.pdf`. Cách chắc nhất là ghi rõ từng câu:

```markdown
Q: TCP khác UDP ở điểm nào?
A: TCP có kết nối, đảm bảo dữ liệu đến đủ và đúng thứ tự. UDP thì không.

Hỏi: DNS làm gì?
Đáp: Đổi tên miền thành địa chỉ IP.
```

- Câu hỏi và đáp án dài nhiều dòng được. Không có đáp án cũng được, Claude tự chấm
  theo hiểu biết của nó.
- File không có dòng `Q:` nào (ghi chú, giáo trình...) thì Claude đọc và lấy câu hỏi
  có sẵn, hoặc tự soạn tối đa 40 câu. Kết quả lưu ở `~/.cache/sec-tools/`, sửa file thì
  soạn lại. Xem trước bằng `quiz check`.
- Câu hỏi ra ngẫu nhiên, hết lượt mới lặp lại. PDF scan (chỉ có ảnh) không đọc được.

### Đang làm việc thì không hỏi

Tới giờ mà bạn đang làm việc thì câu hỏi chờ, tới lúc bạn nghỉ mới hiện. Tool nhìn cửa
sổ đang ở phía trước và lần cuối bạn chạm phím, chuột:

| Tình trạng | Được coi là |
|---|---|
| Trình duyệt đang mở trang có domain chứa `github`, `hasura`, `grafana`, `fastboy` hoặc `linear` | Đang làm việc |
| Trình duyệt đang mở mọi trang khác; app như VLC, Spotify, Steam; hoặc chỉ có desktop | Rảnh, hỏi sau khi kéo dài 2 phút |
| Claude Code đã chạy 1 phút trong repo đang mở ở VS Code (hoặc trong terminal), và bạn không chạm phím, chuột 1 phút | Đang đợi Claude, hỏi luôn |
| Không chạm phím, chuột 5 phút | Rời máy, hỏi luôn (quay lại là gặp câu hỏi) |
| Mọi app khác, kể cả app lạ | Đang làm việc |

Tiêu đề tab nhiều khi không có tên trang (`Portal`, `D2-2269 ...` của Linear), nên tool
tìm tiêu đề đó trong lịch sử của trình duyệt (Chrome, Chromium, Brave, Edge, Firefox) để
biết domain. Lịch sử chỉ được đọc trên máy. Trang vừa mở chưa kịp vào lịch sử (khoảng 10
giây) thì xét theo chữ trong tiêu đề.

Xem từng cửa sổ được tính là gì bằng `sec-tools quiz activity`: chạy rồi chuyển qua lại
giữa các cửa sổ. Sửa bằng file `~/.config/sec-tools/quiz-activity`, dòng trên được xét
trước, chạy lại `start` để áp dụng:

```
# VS Code đang mở repo trong thư mục nào
work: ~/Workspace/Work
free: ~/Workspace/Learn
# từ có trong tên app, tiêu đề hoặc domain của trang
work: docs.rs
work: khoá học
free: discord
```

Dòng bắt đầu bằng `~/` hoặc `/` là thư mục, chỉ áp dụng cho VS Code. Hai repo trùng tên ở
hai thư mục khác nhau thì không phân biệt được, tính là đang làm việc. Terminal riêng
không xét theo thư mục.

Claude chạy ở repo khác với cửa sổ phía trước thì không tính là đang đợi; Claude đang chờ
bạn trả lời hay cấp quyền cũng vậy. Trạng thái này đọc từ `~/.claude/sessions`, là file
nội bộ của Claude Code: nếu bản sau đổi định dạng thì tool chỉ mất phần này.

`--now` hỏi câu đầu ngay dù đang làm gì. `--always` (ô "While working" trong giao diện)
tắt hẳn phần này. Lúc tool đang chạy, bấm `Ctrl+Alt+Q` ở bất kỳ cửa sổ nào thì câu hỏi
hiện ngay, không chờ đến lượt, kể cả khi đang làm việc hay đang dùng micro. Câu sau vẫn
đến theo nhịp bình thường. Tên cửa sổ chỉ được đọc trên máy, không lưu và không gửi cho Claude.

### Trên màn hình câu hỏi

| Phím | Tác dụng |
|---|---|
| `Enter` | Gửi câu trả lời |
| `F2` | Đổi kiểu gõ tiếng Việt: VNI, Telex, tắt. Gõ không dấu Claude vẫn hiểu |
| Mũi tên, `Home`, `End` | Di chuyển con trỏ để sửa giữa câu |
| `Backspace`, `Delete` | Xoá chữ trước, sau con trỏ |
| `Ctrl-U` | Xoá hết ô nhập |
| `F12` | Có việc gấp: mở máy ngay, không cần mật khẩu. Câu sau đến theo nhịp bình thường |
| `F1` | Mở máy bằng mật khẩu đăng nhập, các câu sau vẫn theo nhịp cũ |
| `F3` | Mở trình duyệt để tra cứu. `F3` lần nữa thì quay lại câu hỏi |

- **Tra cứu**: `F3` mở một trình duyệt riêng (Chrome/Chromium/Brave/Edge, không có thì
  Firefox) vào thẳng ChatGPT, có profile riêng nên đăng nhập được giữ cho lần sau. Chỉ dùng được đúng trình
  duyệt đó: chuyển sang cửa sổ khác là câu hỏi phủ lại ngay. Trình duyệt vẫn mở phía sau,
  `F3` để quay lại; đóng nó rồi `F3` thì mở cái mới. Trả lời xong thì trình duyệt tự đóng.
  Trong trình duyệt chưa gõ câu trả lời được, phải `F3` về màn hình câu hỏi. `F12` vẫn
  thoát được ngay cả khi đang ở trình duyệt.
- Bộ gõ của máy không vào được màn hình này nên tool tự gõ dấu. Kiểu gõ lúc đầu lấy theo
  ibus-bamboo, không có thì là VNI. Telex có thể làm sai từ tiếng Anh (`server` thành `sever`).
- Phía trên câu hỏi có tên hệ thống (màu vàng): lấy từ tiêu đề mục `#`, `##`... gần nhất
  phía trên câu đó trong file. File không có `Q:`/`A:` thì Claude ghi chủ đề cho từng câu.
- Chỉ cần đúng ý chính tổng quát, không cần giống đáp án hay đủ mọi ý.
- Sai thì có gợi ý, lần sau rõ hơn lần trước. Sai 3 lần thì hiện đáp án và chuyển sang câu khác.
- **Câu đã thuộc được nghỉ**: một câu trả lời đúng 3 lần liên tiếp mà không mở trình duyệt
  (`F3`) thì 1 tuần sau mới hỏi lại. Có mở trình duyệt, hoặc sai đến mức bị hiện đáp án,
  thì đếm lại từ đầu. Tiến độ lưu ở `~/.local/share/sec-tools/quiz-progress.json` (xoá file
  này để đếm lại hết). Mọi câu đều đang nghỉ thì vẫn hỏi như thường.
- **Không bị kẹt**: Claude không chấm được (mất mạng, hết lượt, quá 60 giây) thì hiện
  đáp án và cho mở máy. Tool bị tắt hay lỗi thì màn hình tự mở.
- Micro đang được dùng (đang họp) hoặc máy đang khóa thì câu hỏi cũng hoãn lại. Micro Bluetooth không nhận ra được.

### Cần có

- Linux, phiên đăng nhập **X11** (Xorg), hoặc **Windows** 10/11. Chưa chạy được trên
  Wayland và macOS.
- Lệnh `claude` (Claude Code) đã đăng nhập. Mỗi lần chấm là một lần gọi Claude, tính vào
  tài khoản đó; câu hỏi và câu trả lời được gửi đi. Đổi model bằng `--model`.
- `pdftotext` (`sudo apt install poppler-utils`) nếu dùng PDF.

Đây là công cụ tự ép mình học, **không phải khóa bảo mật**: người biết cách vẫn thoát
được, ví dụ `Ctrl-Alt-F3` rồi đăng nhập và tắt tool.

### Trên Windows (bản đầu, chưa thử trên máy thật)

- Câu hỏi là một cửa sổ luôn nằm trên cùng, phủ mọi màn hình. Một hook bàn phím giữ hết
  phím, kể cả `Alt+Tab`, phím Windows, `Alt+F4`. `Ctrl+Alt+Del` và `Win+L` thì Windows
  không cho giữ, nên luôn thoát được bằng Task Manager.
- Tự gõ dấu VNI/Telex như trên Linux. Unikey, EVKey không gõ vào được màn hình câu hỏi.
- `F1`: mật khẩu Windows của tài khoản (tài khoản Microsoft thì là mật khẩu online, không
  phải mã PIN).
- `F3` mở Chrome, không có thì Brave, Edge, Firefox, với profile riêng ở
  `%LOCALAPPDATA%\sec-tools`.
- Biết đang làm việc hay rảnh, có đang dùng micro không theo cách của Windows. Lịch sử
  trình duyệt đọc từ profile của Chrome, Edge, Brave, Vivaldi, Opera, Firefox.
- Lệnh `claude` cài bằng npm (`claude.cmd`) cũng được: tool chạy thẳng script của nó bằng
  `node`.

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

### Thử phần tự cập nhật mà không chạy bản mới

Cờ ẩn `--dry-run-update` chạy đủ các bước cập nhật: tải, so SHA-256, giải nén,
thay file. Chỉ bỏ bước chạy file mới (cả bước kiểm tra `--version` lẫn bước mở
bản mới), thay vào đó in đường dẫn và SHA-256 của file mới. Tiện khi Windows Smart
App Control chặn file chưa ký.

```sh
sec-tools --dry-run-update          # bản mới nhất trên GitHub Releases
sec-tools --dry-run-update 0.1.11   # một bản cụ thể, kể cả bản đang cài
```

File được thay **thật**: binary cũ được giữ lại thành `sec-tools.old` ngay
cạnh nó, muốn quay lại thì đổi tên về như cũ. Muốn khỏi đụng bản đang cài thì chạy bằng binary dựng ở
`target/debug/`: `cargo run -- --dry-run-update`.

Phần "bản mới chạy lên, bản cũ thoát theo mã thoát của nó" có unit test riêng
trong `app/src/update.rs`. Test dùng một chương trình có sẵn trên máy làm "bản mới"
giả: `cmd.exe` của Windows (Microsoft đã ký, nên Smart App Control không chặn),
`/bin/sh` trên Linux/macOS.

### Thêm tool mới

1. Tạo crate thư viện trong `tools/<tên>`, ghi kết quả ra `Write` thay vì `println!`.
2. Khai báo nó trong [app/src/registry.rs](app/src/registry.rs) (tên, mô tả, các ô nhập):
   giao diện terminal tự sinh menu và form từ đó.
3. Thêm lệnh con tương ứng trong [app/src/main.rs](app/src/main.rs) nếu muốn gọi trực tiếp.
