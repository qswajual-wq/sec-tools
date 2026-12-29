# Bộ câu hỏi ôn tập Case Study Hệ Thống Phần Mềm

Phần 0 tới 13 và phụ lục soạn từ `Case-Study-He-Thong-Phan-Mem.pdf` (bản 1.2), số trong ngoặc là số case trong tài liệu.
Phần 14 là tình huống hay gặp khi đi làm, có câu dựa theo mục "Biến thể tình huống" của tài liệu.
Phần 15 là sự cố thật đã công bố, soạn từ các bài sau:

- GitLab 2017: https://about.gitlab.com/blog/postmortem-of-database-outage-of-january-31/
- Knight Capital 2012: https://www.sec.gov/news/press-release/2013-222
- AWS S3 2017: https://aws.amazon.com/message/41926/
- GitHub 2018: https://github.blog/2018-10-30-oct21-post-incident-analysis/
- O2 / Ericsson 2018: https://techcrunch.com/2018/12/07/heres-what-caused-yesterdays-o2-and-softbank-outages
- Cloudflare 2019: https://blog.cloudflare.com/details-of-the-cloudflare-outage-on-july-2-2019
- Facebook 2021: https://engineering.fb.com/2021/10/05/networking-traffic/outage-details/
- Roblox 2021: https://about.roblox.com/newsroom/2022/01/roblox-return-to-service-10-28-10-31-2021
- CrowdStrike 2024: https://www.crowdstrike.com/en-us/blog/channel-file-291-rca-available/
- AWS DynamoDB 2025: https://www.infoq.com/news/2025/11/aws-dynamodb-outage-postmortem
- Cloudflare 2025: https://blog.cloudflare.com/18-november-2025-outage/

Từ chuyên ngành để tiếng Anh. Đáp án chỉ ghi ý chính, trả lời đúng ý tổng quát là được.

## Khung phân tích chung

Q: Khi đang xử lý sự cố, nên tách cách giải quyết thành ba mức nào? (Chương 0)
A: Cầm máu (vài phút), sửa đúng (vài ngày), sửa tận gốc (vài tuần). Không trộn ba thứ với nhau khi đang có sự cố.

Q: Khi tìm nguyên nhân gốc, vì sao dừng ở "do bug code" là chưa đủ? (Chương 0)
A: Phải hỏi tại sao nhiều lần, tới khi thấy thiết kế nào cho phép bug xảy ra hoặc quy trình nào không bắt được nó. Chỉ sửa bug thì lỗi cùng loại vẫn quay lại.

## 1. Payment

Q: Gọi payment gateway bị timeout thì có nên coi là thất bại rồi gửi lại request mới không? Vì sao? (1.1)
A: Không. Timeout không có nghĩa là thất bại: request đầu có thể đã được xử lý, chỉ là response không về kịp. Gửi request mới sẽ trừ tiền khách hai lần.

Q: Làm sao để retry thanh toán mà không trừ tiền khách hai lần? (1.1)
A: Dùng idempotency key: tạo key và lưu vào DB trước khi gọi, mọi lần retry gửi lại đúng key đó. Khi timeout thì chuyển sang trạng thái UNKNOWN và hỏi lại gateway trước khi tạo lần thanh toán mới.

Q: Code xử lý webhook không nên giả định những điều gì về cách webhook được gửi tới? (1.2)
A: Không được giả định webhook đến đúng một lần, đúng thứ tự và luôn luôn đến. Nó có thể trùng, sai thứ tự, trễ hoặc mất.

Q: Đơn đã refund lại nhảy về "Paid" do webhook cũ đến muộn. Ngăn việc này bằng cách nào? (1.2)
A: Dùng state machine chỉ cho phép các bước chuyển trạng thái hợp lệ. REFUNDED sang PAID không hợp lệ thì bỏ qua và ghi log, không ghi đè. Có thể hỏi lại gateway để lấy trạng thái thật.

Q: Vì sao không nên lưu tiền bằng float, và nên lưu bằng gì? (1.3)
A: Float bị sai số làm tròn, cộng dồn sẽ lệch tiền. Nên lưu số nguyên theo đơn vị nhỏ nhất (đồng, cent) hoặc kiểu NUMERIC/decimal.

Q: Ledger append-only giúp gì khi đối soát bị lệch tiền? (1.3)
A: Mỗi khoản thu, hoàn, phí là một dòng riêng, không sửa đè, nên có dấu vết để truy ra giao dịch gây lệch. Số dư là tổng các dòng.

Q: Một payment gateway bị sập làm treo cả trang checkout, kể cả COD. Nguyên nhân là gì? (1.4)
A: Request chờ gateway chiếm hết thread vì không có timeout hợp lý, không tách tài nguyên riêng cho từng gateway (bulkhead) và không có circuit breaker để báo lỗi nhanh.

Q: Circuit breaker hoạt động như thế nào? (1.4)
A: Khi tỉ lệ lỗi vượt ngưỡng thì ngắt mạch một thời gian: trả lỗi ngay, không gọi dịch vụ đang hỏng nữa. Sau đó thử lại, ổn thì đóng mạch.

## 2. Order & Inventory

Q: Code có kiểm tra "stock > 0" mà flash sale vẫn bán lố hàng. Vì sao? (2.1)
A: Race condition kiểu check-then-act: nhiều request cùng đọc một số stock cũ, cùng thấy còn hàng rồi cùng trừ.

Q: Nêu một cách trừ stock an toàn khi có nhiều request cùng lúc. (2.1)
A: Để DB quyết định bằng một lệnh atomic: UPDATE trừ stock kèm điều kiện stock >= 1, không dòng nào bị đổi thì báo hết hàng. Cũng có thể dùng optimistic lock, SELECT FOR UPDATE hoặc Redis DECR.

Q: Lưu đơn vào DB rồi mới publish event. App crash ở giữa thì xảy ra chuyện gì, và pattern nào giải quyết? (2.2)
A: Đơn đã lưu nhưng các service khác không biết (dual write). Dùng Outbox: ghi event vào bảng outbox trong cùng transaction với đơn, một worker riêng đọc bảng đó và publish.

Q: Saga xử lý thế nào khi một bước giữa chừng thất bại, ví dụ đã trừ stock và trừ tiền nhưng không tạo được vận đơn? (2.2)
A: Chạy các bước compensation theo thứ tự ngược lại cho những bước đã xong: refund, trả lại stock.

Q: Vì sao khi tạo đơn phải copy giá, thuế, giảm giá vào order_items thay vì JOIN sang bảng products? (2.3)
A: Giá sản phẩm có thể đổi sau này, JOIN sẽ làm đơn cũ đổi giá theo. Đơn cần giữ snapshot giá tại lúc mua và không đổi nữa.

Q: Giá thay đổi giữa lúc xem giỏ và lúc thanh toán thì hệ thống nên làm gì? (2.3)
A: Báo cho khách giá đã thay đổi và hiển thị lại để xác nhận, không âm thầm charge số mới. Dùng một báo giá đã chốt (quote) có thời hạn.

## 3. Booking

Q: Vì sao chống trùng lịch hẹn khó hơn chống bán lố stock (oversell)? (3.1)
A: Vì phải kiểm tra các khoảng thời gian giao nhau, không phải một con số, nên không dùng được UNIQUE thường hay lệnh trừ atomic. Lại có nhiều kênh đặt, mỗi kênh kiểm tra một kiểu.

Q: Làm sao để chắc chắn một nhân viên không bị đặt hai lịch chồng nhau, dù đặt từ kênh nào? (3.1)
A: Đặt constraint ở DB, ví dụ exclusion constraint của PostgreSQL, và cho mọi kênh đi qua cùng một đường ghi. DB không hỗ trợ thì lock theo nhân viên trước khi kiểm tra và ghi.

Q: Lịch lặp "thứ Hai 9:00" ở Mỹ bị lệch 1 giờ sau ngày đổi giờ. Vì sao? (3.2)
A: Do lưu giờ UTC cố định hoặc cộng 7×24 giờ. Khi đổi giờ (DST), cùng 9:00 địa phương lại ứng với giờ UTC khác.

Q: Nên lưu lịch hẹn và lịch lặp thế nào để không bị lệch khi đổi giờ? (3.2)
A: Lưu cả thời điểm tuyệt đối lẫn giờ địa phương kèm timezone của địa điểm. Lịch lặp thì lưu quy tắc và sinh từng lịch bằng thư viện có hiểu timezone.

Q: Tăng worker từ 1 lên 3 thì khách nhận 3 SMS reminder giống nhau. Vì sao, và sửa thế nào? (3.3)
A: Nhiều worker cùng quét và cùng thấy lịch chưa nhắc. Cần mỗi worker giành (claim) dòng trước khi gửi, ví dụ FOR UPDATE SKIP LOCKED, và UNIQUE theo lịch hẹn với loại reminder.

Q: Làm sao tránh gửi reminder cho lịch vừa bị hủy? (3.3)
A: Đọc lại trạng thái lịch mới nhất ngay trước khi gửi, và khi hủy lịch thì hủy luôn các reminder đang chờ.

## 4. Notification & Messaging

Q: Poison message là gì và gây hại thế nào? (4.1)
A: Là message lỗi khiến consumer luôn xử lý thất bại. Nếu retry vô hạn thì nó chặn cả partition, các message phía sau bị kẹt.

Q: Lỗi tạm thời và lỗi vĩnh viễn khi xử lý message nên được xử lý khác nhau thế nào? (4.1)
A: Lỗi tạm thời thì retry có giới hạn, có backoff và jitter. Lỗi vĩnh viễn như payload sai thì đưa thẳng vào dead-letter queue, không retry.

Q: Gửi campaign 500.000 SMS làm mã OTP tới trễ 25 phút. Nên thiết kế lại thế nào? (4.2)
A: Tách queue theo priority, OTP có queue và worker riêng. Rate limit việc gửi campaign và rải đều theo thời gian.

Q: Gửi thông báo cho 1 triệu user, job chết giữa chừng. Làm sao chạy lại mà không gửi trùng cho người đã nhận? (4.3)
A: Ghi sẵn danh sách người nhận vào bảng kèm trạng thái từng người, xử lý theo batch. Chạy lại thì chỉ gửi những dòng còn PENDING.

## 5. Auth, Session & Multi-tenant

Q: Vì sao đã logout hoặc đổi mật khẩu mà JWT cũ vẫn dùng được? (5.1)
A: Server chỉ kiểm tra chữ ký và hạn của token, không tra DB, nên token còn hạn là còn dùng được. Logout chỉ xóa token ở phía client.

Q: Nêu một cách để revoke được JWT. (5.1)
A: Access token ngắn hạn đi với refresh token lưu ở DB có thể revoke. Cần tức thì thì dùng denylist trong Redis hoặc tăng token_version của user.

Q: Xoay key ký token mà không làm user bị 401 hàng loạt thì làm thế nào? (5.2)
A: Cho key cũ và key mới cùng tồn tại một thời gian: công bố key mới trước, rồi mới ký bằng key mới, chờ token cũ hết hạn mới gỡ key cũ. Token có kid để biết dùng key nào.

Q: Dev quên điều kiện WHERE merchant_id nên lộ dữ liệu của merchant khác. Vấn đề thật sự ở thiết kế là gì? (5.3)
A: Hệ thống "mặc định mở", việc cô lập dựa vào trí nhớ của từng dev thay vì kiến trúc. Quên một chỗ là lộ.

Q: Làm sao để dù dev quên lọc tenant thì dữ liệu vẫn không bị lộ? (5.3)
A: Mặc định đóng: tầng truy vấn tự thêm filter tenant, và bật Row-Level Security ở DB để DB tự chặn. Nên có nhiều lớp bảo vệ, kèm ID khó đoán như UUID.

## 6. Database & Migration

Q: Vì sao một lệnh ALTER TABLE có thể làm cả hệ thống đứng, dù trên staging chạy rất nhanh? (6.1)
A: Nó lock bảng, và nếu phải ghi lại cả bảng lớn thì lock rất lâu. Mọi query sau nó phải xếp hàng chờ, kể cả SELECT. Staging ít dữ liệu nên không thấy.

Q: Nêu ý tưởng chính của cách migration Expand / Contract. (6.1)
A: Chia nhỏ thành nhiều bước tương thích ngược: thêm cột mới trước, code ghi cả hai cột, backfill dữ liệu cũ theo batch, chuyển sang đọc cột mới, sau cùng mới xóa cột cũ.

Q: Vừa tạo đơn xong mà trang chi tiết báo "Không tìm thấy đơn". Nguyên nhân thường là gì khi có read replica? (6.2)
A: Replica lag: replica sao chép async nên chưa kịp có dữ liệu vừa ghi vào primary, trong khi trang chi tiết đọc từ replica.

Q: Xử lý thế nào để user luôn đọc được dữ liệu mình vừa ghi khi dùng read replica? (6.2)
A: Read-your-writes: sau khi ghi, cho user đó đọc từ primary trong vài giây, hoặc chỉ dùng replica khi nó đã bắt kịp vị trí vừa ghi.

Q: Lỗi N+1 query là gì và sửa thế nào? (6.3)
A: Lấy danh sách bằng 1 query rồi mỗi phần tử lại chạy thêm 1 query. Sửa bằng eager load, JOIN hoặc một query WHERE id IN (...).

Q: Vì sao pagination bằng OFFSET chậm ở trang sau, và nên thay bằng gì? (6.3)
A: DB phải đọc rồi bỏ hết các dòng trước OFFSET. Thay bằng keyset pagination: lấy tiếp từ bản ghi cuối của trang trước, có index phù hợp.

Q: Mọi request treo chờ connection trong khi CPU của DB lại thấp. Nguyên nhân thường là gì? (6.4)
A: Cạn connection pool: connection bị giữ mà không làm gì, ví dụ gọi API ngoài trong transaction, bị leak, hoặc tổng pool của các pod vượt max_connections.

Q: Vì sao không nên gọi API bên ngoài trong một transaction DB? (6.4)
A: Transaction giữ connection suốt lúc chờ API. API chậm là pool cạn và các request khác bị treo. Nên gọi trước hoặc sau transaction, hay dùng outbox.

## 7. Reporting & Data Pipeline

Q: Dashboard, kế toán và app mobile ra ba con số doanh thu khác nhau. Nguyên nhân gốc là gì? (7.1)
A: "Doanh thu" không có một định nghĩa chung: tip, giảm giá, refund, ngày tính, timezone. Mỗi nơi tự viết công thức riêng.

Q: Làm sao để mọi report ra cùng một con số? (7.1)
A: Định nghĩa từng metric một lần và được các bên duyệt, tính ở một nơi duy nhất (semantic/metric layer), mọi màn hình đọc từ đó.

Q: Vì sao không nên chạy report nặng trên cùng DB với giao dịch? (7.2)
A: Report quét rất nhiều dữ liệu, giành CPU và connection nên làm giao dịch chậm. Nhu cầu của OLTP và OLAP khác nhau, cần tách ra.

Q: Nêu một cách làm report tháng nhanh hơn mà không phải quét hàng triệu dòng mỗi lần xem. (7.2)
A: Tính sẵn (pre-aggregate), ví dụ bảng tổng theo ngày cập nhật dần, report tháng chỉ cộng khoảng 30 dòng. Cũng có thể dùng warehouse riêng.

Q: ETL ban đêm fail mà hai tuần sau mới có người biết. Thiếu những gì? (7.3)
A: Thiếu monitoring kết quả: cron chỉ biết đã chạy, không biết có thành công. Cần alert khi fail hoặc không chạy đúng giờ, và kiểm tra data quality như số dòng, tổng tiền.

Q: Làm sao để chạy lại pipeline của một ngày mà dữ liệu không bị nhân đôi? (7.3)
A: Làm pipeline idempotent: xóa rồi ghi lại toàn bộ phần dữ liệu của ngày đó, hoặc MERGE/upsert theo key, thay vì INSERT thêm.

## 8. API Gateway & Integration

Q: Một service phụ như "gợi ý sản phẩm" bị chậm làm sập cả site. Nên gọi service không quan trọng thế nào? (8.1)
A: Coi nó là tùy chọn: timeout rất ngắn, có circuit breaker, lỗi thì dùng fallback: bỏ qua và hiển thị mặc định. Có thể tính trước và cache.

Q: Vì sao retry không giới hạn lại làm sự cố nặng thêm? (8.1)
A: Hệ thống đang overload mà retry làm số request tăng gấp nhiều lần. Cần giới hạn số lần, có backoff và jitter.

Q: Load shedding là gì? (8.1)
A: Khi overload thì chủ động từ chối nhanh một phần request, ưu tiên giữ phần quan trọng như checkout, thay vì nhận hết rồi tất cả cùng chậm và chết.

Q: Cache stampede là gì? (8.2)
A: Một key nóng hết hạn, rất nhiều request cùng cache miss và cùng chạy query nặng, làm DB overload.

Q: Nêu một cách chống cache stampede. (8.2)
A: Chỉ cho một request tính lại, các request khác chờ hoặc dùng giá trị cũ (single-flight, stale-while-revalidate). Thêm độ lệch ngẫu nhiên cho TTL, nạp cache trước sau deploy.

Q: Đối tác đổi "delivered" thành "DELIVERED" và hệ thống sai suốt 9 ngày không ai biết. Nên thiết kế phần tích hợp thế nào? (8.3)
A: Có lớp adapter dịch dữ liệu đối tác sang model của mình (anti-corruption layer). Gặp giá trị lạ thì báo lỗi và alert, không âm thầm bỏ qua. Theo dõi cả metric nghiệp vụ.

Q: Một đối tác gọi API quá nhiều làm mọi khách khác bị chậm. Giải quyết thế nào? (8.4)
A: Rate limit theo từng client/tenant, vượt thì trả 429 kèm Retry-After, và giới hạn số request chạy cùng lúc (concurrency). Nên cho đối tác webhook hoặc API lấy phần thay đổi thay vì gọi liên tục.

## 9. Distributed System

Q: Vì sao lock Redis có TTL không bảo đảm chỉ một worker chạy? (9.1)
A: Worker giữ lock có thể bị treo quá TTL, lock hết hạn và worker khác lấy được. Worker cũ tỉnh dậy vẫn tưởng mình giữ lock và ghi tiếp.

Q: Fencing token hoạt động thế nào? (9.1)
A: Mỗi lần cấp lock kèm một số tăng dần, lệnh ghi phải mang số đó. Nơi lưu dữ liệu từ chối số cũ hơn số lớn nhất đã thấy, nên worker cũ không ghi được.

Q: Vì sao không nên dùng giờ của từng máy để quyết định bản ghi nào mới hơn? (9.2)
A: Đồng hồ các máy lệch nhau và có thể nhảy, nên bản cũ có thể đè bản mới. Nên dùng version hoặc số thứ tự tăng dần do DB cấp.

Q: Cluster 3 node vì sao không được restart 2 node cùng lúc? (9.3)
A: Cần đa số (2 trên 3) để có quorum. Mất 2 node là mất quorum, cluster từ chối ghi. Phải update từng node (rolling update) và chờ node đó khỏe lại.

## 10. Xây dựng Payment Gateway

Q: Tokenization giúp thu hẹp phạm vi PCI như thế nào? (10.1)
A: Số thẻ đi thẳng vào một kho riêng (vault) và đổi thành token. Các service khác chỉ thấy token nên không chạm số thẻ, không nằm trong phạm vi PCI.

Q: User đóng tab giữa lúc nhập OTP 3-D Secure, giao dịch treo "đang xử lý" mãi. Thiết kế thế nào để tránh? (10.2)
A: Lưu trạng thái giao dịch bền trong DB (state machine) có thời hạn, không gắn vào một request hay redirect. Có job quét giao dịch quá hạn để hỏi lại kết quả hoặc hủy và nhả tiền đang giữ.

Q: Soft decline và hard decline khác nhau thế nào, và loại nào được retry? (10.3)
A: Soft decline là lỗi tạm thời như timeout, ngân hàng bận, có thể retry có giới hạn. Hard decline như thẻ mất cắp, gian lận, tài khoản đóng thì không được retry.

## 11. Banking

Q: A chuyển cho B và B chuyển cho A cùng lúc thì bị deadlock. Vì sao, và tránh thế nào? (11.1)
A: Mỗi transaction lock một tài khoản rồi chờ tài khoản kia. Luôn lock theo cùng một thứ tự, ví dụ id nhỏ trước.

Q: Double-entry (bút toán kép) bảo đảm điều gì? (11.1)
A: Mỗi giao dịch ghi cả Nợ và Có trong cùng một transaction và tổng luôn bằng 0, nên sổ luôn cân, tiền không tự sinh ra hay mất đi.

Q: Vì sao ngân hàng cần business date (ngày sổ) tách khỏi giờ đồng hồ? (11.2)
A: Để biết chắc giao dịch gần nửa đêm thuộc ngày nào và tính lãi, sao kê theo số dư cuối business date. Batch chạy trễ hay chạy lại vẫn ra cùng kết quả.

Q: Chuyển tiền liên ngân hàng bị timeout thì app nên hiển thị gì cho khách, và vì sao? (11.3)
A: Hiển thị "đang xử lý", không báo thất bại, vì chưa biết kết quả. Báo thất bại thì khách chuyển lại và có thể mất tiền hai lần. Hệ thống tự hỏi lại kết quả.

## 12. SSO

Q: Vì sao không nên dùng email làm key để tự link tài khoản (account linking) khi đăng nhập bằng Google, Facebook? (12.1)
A: Email có thể đổi và không phải nhà cung cấp nào cũng xác minh. Kẻ xấu có thể tạo tài khoản với email của nạn nhân rồi chiếm tài khoản. Nên định danh bằng cặp (issuer, subject).

Q: Nhân viên nghỉ việc đã bị khóa ở hệ thống SSO mà vẫn vào được các app. Vì sao? (12.2)
A: Mỗi app tự giữ session riêng và không được báo khi tài khoản gốc bị khóa. Cần back-channel logout, session ngắn có kiểm tra lại với IdP, và tự động revoke quyền (SCIM).

Q: Tài khoản "break-glass" dùng để làm gì? (12.3)
A: Là tài khoản admin local để dự phòng, có MFA và được cất kỹ, dùng để vào hệ thống khi SSO bị chết.

## 13. Real-time Chat

Q: Mạng chập chờn làm message bị gửi lại và hiện hai lần. Chống trùng thế nào? (13.1)
A: Client tạo ID duy nhất cho mỗi tin, server đặt UNIQUE theo ID đó. Gửi lại thì server nhận ra và trả ack cũ, không tạo tin mới.

Q: Nên sắp xếp message trong conversation theo gì, và khi reconnect thì lấy tin bị thiếu thế nào? (13.1)
A: Theo số thứ tự (seq) do server cấp cho từng conversation, không theo giờ của client. Khi reconnect, client gửi seq cuối đã nhận để lấy các tin sau đó.

Q: Tăng từ 1 lên 4 node WebSocket thì A nhắn mà B không nhận được. Vì sao, và sửa thế nào? (13.2)
A: Mỗi node chỉ biết các connection của mình, A và B nằm ở hai node khác nhau. Dùng Pub/Sub chung như Redis hay NATS để các node chuyển tin cho nhau.

Q: Mỗi lần deploy thì 100.000 client cùng reconnect và làm sập server. Giảm thế nào? (13.2)
A: Ngắt connection từ từ theo đợt (graceful drain) thay vì cùng lúc, client reconnect có backoff và jitter, server rate limit số connection mới.

Q: Fan-out on write và fan-out on read khác nhau thế nào, và nhóm lớn nên dùng loại nào? (13.3)
A: On write ghi một bản cho từng người nhận, hợp với chat nhỏ. On read lưu tin một lần, người dùng đọc từ conversation, hợp với nhóm lớn.

Q: Số tin chưa đọc (unread count) nên tính thế nào để không bị lệch? (13.3)
A: Suy ra từ số thứ tự: seq cuối của conversation trừ seq mà người đó đã đọc tới, không dùng counter cộng trừ.

## Phụ lục: monitoring và postmortem

Q: Kể bốn tín hiệu vàng (golden signals) khi monitoring một service. (Phụ lục A)
A: Latency, traffic, errors, saturation (mức dùng hết tài nguyên).

Q: Invariant job là gì? Cho một ví dụ. (Phụ lục A)
A: Là query chạy định kỳ để kiểm tra điều không bao giờ được xảy ra, kết quả phải bằng 0. Ví dụ đơn bị charge thành công hơn một lần, stock âm.

Q: Một alert tốt phải cho người on-call biết điều gì? (Phụ lục A)
A: Ảnh hưởng tới ai và phải làm gì tiếp theo (có runbook). Alert không dẫn tới hành động nào thì nên xóa.

Q: Vì sao "nhắc team cẩn thận hơn" không đủ làm action item sau sự cố? (Phụ lục B)
A: Nó dựa vào trí nhớ con người nên lỗi sẽ quay lại. Cần ít nhất một việc khiến lỗi không thể xảy ra (constraint, thiết kế) hoặc bị bắt tự động trước production (test, CI).

## 14. Tình huống hay gặp khi đi làm

Q: Vừa deploy xong 5 phút thì error rate tăng từ 0,1% lên 15%. Bạn chưa biết bug ở đâu. Việc đầu tiên nên làm là gì? (Thực tế)
A: Rollback về bản trước (hoặc tắt feature flag) để cầm máu trước, tìm nguyên nhân sau. Kiểm tra trước là bản cũ còn chạy được với schema DB hiện tại.

Q: Bạn chạy nhầm UPDATE thiếu WHERE trên DB production, cả bảng khách hàng bị sửa. Xử lý thế nào ngay lúc đó? (Thực tế)
A: Còn trong transaction thì ROLLBACK. Đã commit thì báo team ngay, chặn việc ghi tiếp vào bảng, rồi lấy lại dữ liệu từ backup hoặc point-in-time recovery ở một DB khác và chép về. Không tự sửa mò một mình.

Q: Làm gì để không ai có thể lỡ tay xóa hay sửa cả bảng trên production nữa? (Thực tế)
A: Mặc định chỉ có quyền read-only, muốn sửa phải qua script được review. Chạy trong transaction, SELECT xem trước số dòng, và có backup đã test restore.

Q: Server báo "No space left on device", app không ghi được gì. Thủ phạm hay gặp nhất là gì và phòng thế nào? (Thực tế)
A: Thường là log phình to, file tạm hoặc Docker image cũ. Dọn để cầm máu, sau đó bật log rotation, giới hạn dung lượng và đặt alert khi disk tới khoảng 80%.

Q: Sáng thứ Hai cả website báo lỗi chứng chỉ không an toàn, dù không ai deploy gì. Chuyện gì đã xảy ra và làm sao để không lặp lại? (Thực tế)
A: TLS certificate hết hạn. Cần tự động gia hạn, và alert khi cert còn khoảng 30 ngày để biết cả khi việc gia hạn tự động bị fail.

Q: Dev push nhầm AWS key lên một repo public trên GitHub rồi xóa commit ngay sau 2 phút. Vậy đã an toàn chưa? Phải làm gì? (Thực tế)
A: Chưa. Bot quét GitHub liên tục và key vẫn còn trong git history. Phải revoke key ngay và tạo key mới, xem log xem key đã bị dùng chưa, rồi thêm secret scanning trước khi push.

Q: Staging chạy tốt, lên production thì app không start được vì thiếu một biến môi trường. Phòng lỗi này thế nào? (Thực tế)
A: App kiểm tra đủ config lúc start và báo rõ thiếu biến nào. Khai báo config trong code được review cho mọi môi trường, và deploy kiểu rolling để bản lỗi không nhận traffic.

Q: Pod trên Kubernetes cứ chạy vài giờ là bị OOMKilled rồi restart. Bạn điều tra theo hướng nào? (Thực tế)
A: Xem memory tăng dần hay tăng vọt. Tăng dần là memory leak: lấy heap dump, tìm cache không giới hạn hoặc listener không gỡ. Tăng vọt là do một request nặng như load cả bảng. Chỉ tăng limit thì mới là cầm máu.

Q: DB chậm vài giây làm Kubernetes restart toàn bộ pod liên tục, sự cố nặng hơn hẳn. Liveness probe đã được viết sai thế nào? (Thực tế)
A: Liveness probe có kiểm tra cả DB, nên DB chậm là pod khỏe cũng bị restart. Liveness chỉ nên xem process còn sống không, còn dependency thì để readiness probe.

Q: Dev test chức năng gửi mail ở staging, 20.000 khách thật nhận được mail "test 123". Vì sao xảy ra và chặn thế nào? (Thực tế)
A: Staging dùng bản sao dữ liệu production và email provider thật. Phải ẩn danh dữ liệu khi copy về, và môi trường không phải production chỉ gửi vào mail sandbox hoặc danh sách cho phép.

Q: Backup DB chạy mỗi đêm và luôn báo "success". Tới lúc cần thì file backup rỗng. Bài học là gì? (Thực tế)
A: Backup chưa từng restore thử thì chưa phải là backup. Phải test restore định kỳ, kiểm tra kích thước và số dòng, và alert khi bất thường.

Q: Cột id kiểu INT của bảng log chạm mốc khoảng 2,1 tỉ và mọi lệnh INSERT đều lỗi. Vì sao và phòng thế nào? (Thực tế)
A: Hết giá trị của kiểu INT 32-bit. Dùng BIGINT cho bảng lớn, và theo dõi mức đã dùng của id để chuyển đổi từ sớm, vì đổi kiểu trên bảng khổng lồ rất lâu và gây lock.

Q: Khách bấm "Thanh toán" hai lần vì trang load chậm, và bị tạo hai đơn. Disable nút sau khi bấm đã đủ chưa? (Thực tế)
A: Chưa đủ, vì khách có thể refresh, mở hai tab hoặc mạng tự retry. Client gửi idempotency key tạo lúc mở form, server có UNIQUE theo key đó và trả lại đơn cũ.

Q: Voucher giới hạn 100 lượt nhưng có 150 người dùng được. Lỗi ở đâu và sửa thế nào? (Thực tế)
A: Race condition: code đếm số lượt rồi mới ghi. Dùng một lệnh UPDATE tăng used với điều kiện used < 100, hoặc constraint ở DB, không đổi được dòng nào thì báo hết lượt.

Q: Bạn đổi URL trên trình duyệt từ /orders/1001 thành /orders/1002 và xem được đơn của người khác. Đây là lỗi gì và sửa thế nào? (Thực tế)
A: IDOR, thiếu kiểm tra quyền trên từng bản ghi. Server phải kiểm tra đơn có thuộc về user đang đăng nhập không, ở một tầng chung cho mọi endpoint. Dùng UUID chỉ là lớp phụ.

Q: Sau khi thêm cache, khách B mở trang tài khoản lại thấy tên và đơn hàng của khách A. Nguyên nhân thường là gì? (Thực tế)
A: Cache key thiếu user id hoặc tenant id, hoặc CDN cache cả response riêng tư. Đưa user/tenant vào key và đặt Cache-Control: private cho dữ liệu cá nhân. Phải purge cache ngay.

Q: Redis chỉ dùng để cache mà khi Redis sập thì cả website sập theo. Code sai ở đâu? Có rủi ro gì khi sửa? (Thực tế)
A: Code để lỗi cache làm fail request. Phải coi lỗi cache như cache miss và đọc DB, với timeout ngắn. Rủi ro là toàn bộ tải dồn về DB, nên cần giới hạn hoặc circuit breaker.

Q: Bạn xóa cột cũ trong DB cùng lúc với deploy code mới. Trong vài phút deploy, nhiều request bị lỗi 500. Vì sao? (Thực tế)
A: Khi rolling deploy, pod chạy code cũ vẫn còn và vẫn đọc cột đó. Phải deploy code không dùng cột trước, chờ ổn định, rồi mới xóa cột ở lần sau.

Q: Backend đổi tên một field trong JSON response. Web chạy bình thường nhưng app mobile của nhiều khách bị crash. Vì sao và nên làm thế nào? (Thực tế)
A: Khách chưa update app nên bản cũ vẫn cần field cũ. API phải backward compatible: chỉ thêm field, giữ field cũ một thời gian hoặc dùng API versioning, và theo dõi còn bao nhiêu app cũ.

Q: Khách nhập CSV 10.000 dòng, dòng 500 sai định dạng làm cả file fail, chạy lại thì 499 dòng đầu bị trùng. Thiết kế lại thế nào? (Thực tế)
A: Kiểm tra cả file trước, xử lý theo batch, dòng lỗi thì ghi vào report cho khách sửa thay vì dừng hết. Upsert theo key để chạy lại không bị trùng.

Q: Admin bấm export 2 triệu dòng ra Excel, server hết memory và mọi người bị văng. Nên làm thế nào? (Thực tế)
A: Chạy export ở background job, đọc và ghi từng phần (stream) thay vì load hết vào memory, xong thì gửi link tải. Giới hạn số export chạy cùng lúc.

Q: Queue bình thường trống, sáng nay có 2 triệu message đang chờ và vẫn tăng. Bạn kiểm tra những gì? (Thực tế)
A: So tốc độ vào với tốc độ xử lý: producer có đẩy bất thường không, consumer có chết, chậm hoặc kẹt poison message không. Thêm consumer chỉ có ích khi DB hay API phía sau chịu nổi.

Q: Consumer nhận event "đơn đã tạo" nhưng đọc DB thì không thấy đơn. Một giây sau đọc lại thì có. Nêu hai nguyên nhân có thể. (Thực tế)
A: Event được publish trước khi transaction commit, hoặc consumer đọc từ replica đang bị lag. Dùng outbox để publish sau commit, đọc từ primary hoặc retry có delay.

Q: Code chạy đúng trên máy dev, nhưng trên server thì doanh thu của ngày bị thiếu các đơn trước 7 giờ sáng. Vì sao? (Thực tế)
A: Server cắt ngày theo UTC, còn Việt Nam là UTC+7 nên đơn trước 7 giờ sáng bị tính vào hôm trước. Phải cắt ngày theo timezone của cửa hàng và ghi rõ timezone trong query.

Q: Hóa đơn cloud tháng này tăng gấp 10 lần mà traffic không đổi. Bạn tìm ở đâu và phòng thế nào? (Thực tế)
A: Xem chi phí theo service và theo ngày để thấy lúc bắt đầu tăng. Hay gặp: key bị lộ, vòng lặp gọi function hoặc API, log quá nhiều, tài nguyên quên tắt. Đặt budget alert và quota.

Q: API chạy 50ms ở máy dev nhưng 5 giây ở production với cùng code. Bạn nghĩ tới điều gì đầu tiên và kiểm tra bằng cách nào? (Thực tế)
A: Dữ liệu production lớn hơn nhiều nên lộ ra thiếu index hoặc N+1. Xem trace hoặc slow query log, chạy EXPLAIN trên query với lượng dữ liệu tương đương.

Q: Khách báo lỗi "thỉnh thoảng mới bị", bạn thử mãi không ra. Làm sao để điều tra? (Thực tế)
A: Lấy thời điểm và user cụ thể, tra log và trace theo request id. Tìm điểm chung như một pod, một version, một loại dữ liệu. Chưa đủ thông tin thì thêm log rồi chờ lần sau, không đoán mò để sửa.

Q: Một library nhỏ bạn dùng bị cài mã độc ở bản mới và build tự động kéo về. Phòng loại rủi ro này thế nào? (Thực tế)
A: Supply chain attack. Dùng lockfile để ghim version và hash, không tự lấy bản mới nhất, quét dependency, chờ một thời gian trước khi update, và hạn chế secret trong CI.

Q: Sếp muốn deploy tính năng lớn vào 5 giờ chiều thứ Sáu. Bạn nêu rủi ro gì và đề nghị phương án nào? (Thực tế)
A: Có lỗi thì ít người trực và khó xử lý vào cuối tuần. Đề nghị dời sang đầu tuần, hoặc deploy nhưng tắt bằng feature flag rồi bật dần (canary), có sẵn cách rollback và người on-call.

Q: Đang có sự cố lớn, 8 người cùng vào sửa, mỗi người đổi một thứ và không ai biết thay đổi nào có tác dụng. Nên tổ chức thế nào? (Thực tế)
A: Cử một incident commander điều phối, mỗi lần chỉ đổi một thứ và ghi lại timeline. Có một người riêng lo thông báo cho khách và sếp. Ưu tiên cầm máu trước khi tìm root cause.

## 15. Sự cố thật đã công bố

Q: Năm 2017, một engineer của GitLab xóa nhầm thư mục dữ liệu trên DB primary vì tưởng đang ở máy replica. Khoảng 6 giờ dữ liệu bị mất vì các loại backup đều không dùng được như mong đợi. Rút ra hai bài học. (GitLab 2017)
A: Backup phải được restore thử thường xuyên và có alert khi fail. Lệnh nguy hiểm trên production cần rào chắn: phân biệt rõ máy nào là máy nào, có người thứ hai xem, có runbook.

Q: Năm 2012, Knight Capital deploy code mới nhưng sót 1 trong 8 server. Server đó chạy lại code cũ đã bỏ từ lâu vì một flag cũ được tái sử dụng, công ty mất hơn 440 triệu USD trong khoảng 45 phút. Những lỗi quy trình nào dẫn tới việc này? (Knight Capital 2012)
A: Deploy bằng tay, không kiểm tra mọi server có cùng version. Không xóa dead code, lại dùng lại flag cũ cho nghĩa mới. Có email cảnh báo mà không ai xử lý, và không có kill switch để dừng ngay.

Q: Năm 2017, một lệnh gõ sai tham số đã gỡ quá nhiều server của Amazon S3, làm nhiều website sập theo. Công cụ vận hành nên được thiết kế thế nào để gõ nhầm không gây thảm họa? (AWS S3 2017)
A: Công cụ phải có giới hạn an toàn: gỡ từ từ, từ chối khi xuống dưới mức capacity tối thiểu, có bước xem trước và xác nhận. Không dựa vào việc con người gõ đúng.

Q: Khi S3 sập năm 2017, AWS không cập nhật được trang status vì trang đó cũng phụ thuộc vào S3. Năm 2021 Roblox cũng khó tìm lỗi vì hệ thống monitoring phụ thuộc vào Consul đang hỏng. Bài học chung là gì? (AWS S3 2017, Roblox 2021)
A: Monitoring, trang status và công cụ xử lý sự cố không được phụ thuộc vào chính hệ thống mà chúng theo dõi. Phải tách riêng hạ tầng.

Q: Năm 2018, GitHub mất kết nối giữa hai nơi chỉ 43 giây nhưng dịch vụ bị ảnh hưởng hơn 24 giờ. DB tự failover sang bờ Tây trong khi bờ Đông còn các write chưa được replicate. Vì sao khôi phục lâu như vậy? (GitHub 2018)
A: Hai bên đều có write mà bên kia không có, nên không thể chuyển về ngay mà không mất dữ liệu. Phải restore và đối chiếu. GitHub chọn giữ đúng dữ liệu thay vì chạy lại nhanh. Failover tự động giữa các vùng cần rất thận trọng.

Q: Năm 2018, hàng chục triệu khách của mạng O2 ở Anh mất data gần một ngày vì một certificate trong phần mềm của Ericsson hết hạn. Vì sao lỗi này nguy hiểm dù rất đơn giản, và phòng thế nào? (O2 / Ericsson 2018)
A: Nó làm mọi máy dùng cùng version hỏng cùng một lúc và không liên quan tới lần deploy nào. Cần danh sách mọi certificate kể cả của vendor, alert trước ngày hết hạn và tự động gia hạn.

Q: Năm 2019, một regex mới trong firewall của Cloudflare làm CPU lên 100% trên toàn cầu, nhiều website báo lỗi 502 trong 27 phút. Ngoài việc regex viết dở, sai lầm lớn trong cách deploy là gì? (Cloudflare 2019)
A: Rule được đưa ra toàn cầu cùng một lúc, không qua canary hay rollout từng phần. Cũng thiếu test hiệu năng và giới hạn CPU cho regex. Regex bị backtracking nên thời gian chạy tăng vọt.

Q: Năm 2021, một lệnh bảo trì làm đứt mạng backbone của Facebook. DNS không truy cập được, công cụ nội bộ cũng chết nên engineer phải tới tận data center. Thiết kế nào giúp khôi phục nhanh hơn? (Facebook 2021)
A: Có đường truy cập dự phòng độc lập với mạng chính (out-of-band), công cụ khẩn cấp không phụ thuộc DNS và mạng nội bộ. Diễn tập cả trường hợp mất toàn bộ backbone.

Q: Năm 2021, Roblox sập 73 giờ. Một nguyên nhân là tính năng streaming mới của Consul hoạt động kém khi tải đọc ghi rất cao, và nhiều service lõi dùng chung một cluster Consul. Rút ra bài học gì về kiến trúc và về việc bật tính năng mới? (Roblox 2021)
A: Một cluster chung cho mọi thứ là single point of failure, cần tách ra để giới hạn phạm vi ảnh hưởng. Tính năng mới của hạ tầng phải test với tải thật và bật dần, tắt lại được.

Q: Năm 2024, một file cấu hình của CrowdStrike làm hơn 8 triệu máy Windows lỗi màn hình xanh. Đó không phải bản update phần mềm mà chỉ là "content". Bài học là gì? (CrowdStrike 2024)
A: Config và data cũng có thể làm sập hệ thống như code, nên phải được test và rollout từng đợt như code. Chương trình đọc file phải kiểm tra dữ liệu đầu vào và không crash khi file sai.

Q: Tháng 10/2025, hai tiến trình tự động cùng cập nhật DNS của DynamoDB. Một tiến trình bị chậm, tiến trình kia dọn "bản cũ", và record DNS bị rỗng, kéo theo nhiều dịch vụ AWS ở us-east-1. Đây là loại lỗi gì và chặn thế nào? (AWS 2025)
A: Race condition: tiến trình chậm làm việc dựa trên thông tin đã cũ. Kiểm tra version ngay lúc ghi (như fencing token), không cho xóa bản đang dùng, và từ chối kết quả vô lý như record rỗng.

Q: Tháng 11/2025, đổi quyền trong DB làm một query của Cloudflare trả về dòng trùng, file cấu hình to gấp đôi, vượt giới hạn cứng và làm proxy crash trên toàn mạng. Nên thêm những lớp bảo vệ nào? (Cloudflare 2025)
A: Kiểm tra file sinh ra (kích thước, dòng trùng) trước khi phát đi, rollout từng phần, và proxy gặp file sai thì giữ bản tốt gần nhất thay vì crash. Có cách dừng phát file ngay.

Q: Lỗ hổng Log4Shell cuối năm 2021 nằm trong Log4j, thư viện log mà rất nhiều ứng dụng Java dùng, đôi khi không hề biết. Khi có tin như vậy, việc đầu tiên công ty cần trả lời được là gì? (Log4Shell 2021)
A: Mình có dùng nó không, ở đâu, version nào, kể cả dependency gián tiếp. Cần danh sách dependency của mọi service (SBOM) để vá nhanh, tạm chặn trong lúc chờ vá và kiểm tra dấu hiệu bị tấn công.

Q: Năm 2016, package left-pad chỉ có 11 dòng bị tác giả gỡ khỏi npm, làm build của rất nhiều dự án bị hỏng. Bảo vệ build của mình thế nào? (left-pad 2016)
A: Không để build phụ thuộc hoàn toàn vào registry public: dùng lockfile, có registry mirror hoặc cache nội bộ. Cân nhắc trước khi thêm dependency cho việc quá nhỏ.
