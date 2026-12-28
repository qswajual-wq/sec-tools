# Bộ câu hỏi ôn tập Case Study Hệ Thống Phần Mềm

Soạn từ `Case-Study-He-Thong-Phan-Mem.pdf` (bản 1.2). Số trong ngoặc là số case trong tài liệu.
Đáp án chỉ ghi ý chính, trả lời đúng ý tổng quát là được.

## Khung phân tích chung

Q: Khi đang xử lý sự cố, nên tách cách giải quyết thành ba mức nào? (Chương 0)
A: Cầm máu (vài phút), sửa đúng (vài ngày), sửa tận gốc (vài tuần). Không trộn ba thứ với nhau khi đang có sự cố.

Q: Khi tìm nguyên nhân gốc, vì sao dừng ở "do bug code" là chưa đủ? (Chương 0)
A: Phải hỏi tại sao nhiều lần, tới khi thấy thiết kế nào cho phép bug xảy ra hoặc quy trình nào không bắt được nó. Chỉ sửa bug thì lỗi cùng loại vẫn quay lại.

## 1. Payment

Q: Gọi cổng thanh toán bị timeout thì có nên coi là thất bại rồi gửi lại request mới không? Vì sao? (1.1)
A: Không. Timeout không có nghĩa là thất bại: request đầu có thể đã được xử lý, chỉ là response không về kịp. Gửi request mới sẽ trừ tiền khách hai lần.

Q: Làm sao để retry thanh toán mà không trừ tiền khách hai lần? (1.1)
A: Dùng idempotency key: tạo khóa và lưu vào DB trước khi gọi, mọi lần retry gửi lại đúng khóa đó. Khi timeout thì chuyển sang trạng thái UNKNOWN và hỏi lại gateway trước khi tạo lần thanh toán mới.

Q: Code xử lý webhook không nên giả định những điều gì về cách webhook được gửi tới? (1.2)
A: Không được giả định webhook đến đúng một lần, đúng thứ tự và luôn luôn đến. Nó có thể trùng, sai thứ tự, trễ hoặc mất.

Q: Đơn đã refund lại nhảy về "Paid" do webhook cũ đến muộn. Ngăn việc này bằng cách nào? (1.2)
A: Dùng state machine chỉ cho phép các bước chuyển trạng thái hợp lệ. REFUNDED sang PAID không hợp lệ thì bỏ qua và ghi log, không ghi đè. Có thể hỏi lại gateway để lấy trạng thái thật.

Q: Vì sao không nên lưu tiền bằng float, và nên lưu bằng gì? (1.3)
A: Float bị sai số làm tròn, cộng dồn sẽ lệch tiền. Nên lưu số nguyên theo đơn vị nhỏ nhất (đồng, cent) hoặc kiểu NUMERIC/decimal.

Q: Sổ cái (ledger) append-only giúp gì khi đối soát bị lệch tiền? (1.3)
A: Mỗi khoản thu, hoàn, phí là một dòng riêng, không sửa đè, nên có dấu vết để truy ra giao dịch gây lệch. Số dư là tổng các dòng.

Q: Một cổng thanh toán bị sập làm treo cả trang checkout, kể cả COD. Nguyên nhân là gì? (1.4)
A: Request chờ gateway chiếm hết thread vì không có timeout hợp lý, không tách tài nguyên riêng cho từng gateway (bulkhead) và không có circuit breaker để báo lỗi nhanh.

Q: Circuit breaker hoạt động như thế nào? (1.4)
A: Khi tỉ lệ lỗi vượt ngưỡng thì ngắt mạch một thời gian: trả lỗi ngay, không gọi dịch vụ đang hỏng nữa. Sau đó thử lại, ổn thì đóng mạch.

## 2. Order & Inventory

Q: Code có kiểm tra "stock > 0" mà flash sale vẫn bán lố hàng. Vì sao? (2.1)
A: Race condition kiểu check-then-act: nhiều request cùng đọc một số tồn kho cũ, cùng thấy còn hàng rồi cùng trừ.

Q: Nêu một cách trừ tồn kho an toàn khi có nhiều request cùng lúc. (2.1)
A: Để DB quyết định bằng một lệnh atomic: UPDATE trừ kho kèm điều kiện stock >= 1, không dòng nào bị đổi thì báo hết hàng. Cũng có thể dùng optimistic lock, SELECT FOR UPDATE hoặc Redis DECR.

Q: Lưu đơn vào DB rồi mới publish event. App crash ở giữa thì xảy ra chuyện gì, và pattern nào giải quyết? (2.2)
A: Đơn đã lưu nhưng các service khác không biết (dual write). Dùng Outbox: ghi event vào bảng outbox trong cùng transaction với đơn, tiến trình riêng đọc bảng đó và publish.

Q: Saga xử lý thế nào khi một bước giữa chừng thất bại, ví dụ đã trừ kho và trừ tiền nhưng không tạo được vận đơn? (2.2)
A: Chạy các hành động bù trừ theo thứ tự ngược lại cho những bước đã xong: hoàn tiền, trả lại kho.

Q: Vì sao khi tạo đơn phải copy giá, thuế, giảm giá vào order_items thay vì JOIN sang bảng products? (2.3)
A: Giá sản phẩm có thể đổi sau này, JOIN sẽ làm đơn cũ đổi giá theo. Đơn cần giữ bản chụp (snapshot) giá tại lúc mua và không đổi nữa.

Q: Giá thay đổi giữa lúc xem giỏ và lúc thanh toán thì hệ thống nên làm gì? (2.3)
A: Báo cho khách giá đã thay đổi và hiển thị lại để xác nhận, không âm thầm charge số mới. Dùng một báo giá đã chốt (quote) có thời hạn.

## 3. Booking

Q: Vì sao chống trùng lịch hẹn khó hơn chống bán lố tồn kho? (3.1)
A: Vì phải kiểm tra các khoảng thời gian giao nhau, không phải một con số, nên không dùng được UNIQUE thường hay lệnh trừ atomic. Lại có nhiều kênh đặt, mỗi kênh kiểm tra một kiểu.

Q: Làm sao để chắc chắn một nhân viên không bị đặt hai lịch chồng nhau, dù đặt từ kênh nào? (3.1)
A: Đặt ràng buộc ở DB, ví dụ exclusion constraint của PostgreSQL, và cho mọi kênh đi qua cùng một đường ghi. DB không hỗ trợ thì khóa theo nhân viên trước khi kiểm tra và ghi.

Q: Lịch lặp "thứ Hai 9:00" ở Mỹ bị lệch 1 giờ sau ngày đổi giờ. Vì sao? (3.2)
A: Do lưu giờ UTC cố định hoặc cộng 7×24 giờ. Khi đổi giờ (DST), cùng 9:00 địa phương lại ứng với giờ UTC khác.

Q: Nên lưu lịch hẹn và lịch lặp thế nào để không bị lệch khi đổi giờ? (3.2)
A: Lưu cả thời điểm tuyệt đối lẫn giờ địa phương kèm múi giờ của địa điểm. Lịch lặp thì lưu quy tắc và sinh từng lịch bằng thư viện có hiểu múi giờ.

Q: Tăng worker từ 1 lên 3 thì khách nhận 3 SMS nhắc lịch giống nhau. Vì sao, và sửa thế nào? (3.3)
A: Nhiều worker cùng quét và cùng thấy lịch chưa nhắc. Cần mỗi worker giành (claim) dòng trước khi gửi, ví dụ FOR UPDATE SKIP LOCKED, và UNIQUE theo lịch hẹn với loại nhắc.

Q: Làm sao tránh gửi tin nhắc cho lịch vừa bị hủy? (3.3)
A: Đọc lại trạng thái lịch mới nhất ngay trước khi gửi, và khi hủy lịch thì hủy luôn các tin nhắc đang chờ.

## 4. Notification & Messaging

Q: Poison message là gì và gây hại thế nào? (4.1)
A: Là message lỗi khiến consumer luôn xử lý thất bại. Nếu retry vô hạn thì nó chặn cả partition, các message phía sau bị kẹt.

Q: Lỗi tạm thời và lỗi vĩnh viễn khi xử lý message nên được xử lý khác nhau thế nào? (4.1)
A: Lỗi tạm thời thì retry có giới hạn, có backoff và jitter. Lỗi vĩnh viễn như payload sai thì đưa thẳng vào dead-letter queue, không retry.

Q: Gửi campaign 500.000 SMS làm mã OTP tới trễ 25 phút. Nên thiết kế lại thế nào? (4.2)
A: Tách hàng đợi theo mức ưu tiên, OTP có queue và worker riêng. Giới hạn tốc độ gửi campaign và rải đều theo thời gian.

Q: Gửi thông báo cho 1 triệu user, job chết giữa chừng. Làm sao chạy lại mà không gửi trùng cho người đã nhận? (4.3)
A: Ghi sẵn danh sách người nhận vào bảng kèm trạng thái từng người, xử lý theo lô. Chạy lại thì chỉ gửi những dòng còn PENDING.

## 5. Auth, Session & Multi-tenant

Q: Vì sao đã logout hoặc đổi mật khẩu mà JWT cũ vẫn dùng được? (5.1)
A: Server chỉ kiểm tra chữ ký và hạn của token, không tra DB, nên token còn hạn là còn dùng được. Logout chỉ xóa token ở phía client.

Q: Nêu một cách để thu hồi được JWT. (5.1)
A: Access token ngắn hạn đi với refresh token lưu ở DB có thể thu hồi. Cần tức thì thì dùng denylist trong Redis hoặc tăng token_version của user.

Q: Xoay key ký token mà không làm user bị 401 hàng loạt thì làm thế nào? (5.2)
A: Cho key cũ và key mới cùng tồn tại một thời gian: công bố key mới trước, rồi mới ký bằng key mới, chờ token cũ hết hạn mới gỡ key cũ. Token có kid để biết dùng key nào.

Q: Dev quên điều kiện WHERE merchant_id nên lộ dữ liệu của merchant khác. Vấn đề thật sự ở thiết kế là gì? (5.3)
A: Hệ thống "mặc định mở", việc cô lập dựa vào trí nhớ của từng dev thay vì kiến trúc. Quên một chỗ là lộ.

Q: Làm sao để dù dev quên lọc tenant thì dữ liệu vẫn không bị lộ? (5.3)
A: Mặc định đóng: tầng truy vấn tự thêm filter tenant, và bật Row-Level Security ở DB để DB tự chặn. Nên có nhiều lớp bảo vệ, kèm ID khó đoán như UUID.

## 6. Database & Migration

Q: Vì sao một lệnh ALTER TABLE có thể làm cả hệ thống đứng, dù trên staging chạy rất nhanh? (6.1)
A: Nó khóa bảng, và nếu phải ghi lại cả bảng lớn thì khóa rất lâu. Mọi query sau nó phải xếp hàng chờ, kể cả SELECT. Staging ít dữ liệu nên không thấy.

Q: Nêu ý tưởng chính của cách migration Expand / Contract. (6.1)
A: Chia nhỏ thành nhiều bước tương thích ngược: thêm cột mới trước, code ghi cả hai cột, chép dữ liệu cũ theo lô, chuyển sang đọc cột mới, sau cùng mới xóa cột cũ.

Q: Vừa tạo đơn xong mà trang chi tiết báo "Không tìm thấy đơn". Nguyên nhân thường là gì khi có read replica? (6.2)
A: Replica lag: replica sao chép bất đồng bộ nên chưa kịp có dữ liệu vừa ghi vào primary, trong khi trang chi tiết đọc từ replica.

Q: Xử lý thế nào để user luôn đọc được dữ liệu mình vừa ghi khi dùng read replica? (6.2)
A: Read-your-writes: sau khi ghi, cho user đó đọc từ primary trong vài giây, hoặc chỉ dùng replica khi nó đã bắt kịp vị trí vừa ghi.

Q: Lỗi N+1 query là gì và sửa thế nào? (6.3)
A: Lấy danh sách bằng 1 query rồi mỗi phần tử lại chạy thêm 1 query. Sửa bằng eager load, JOIN hoặc một query WHERE id IN (...).

Q: Vì sao phân trang bằng OFFSET chậm ở trang sau, và nên thay bằng gì? (6.3)
A: DB phải đọc rồi bỏ hết các dòng trước OFFSET. Thay bằng keyset pagination: lấy tiếp từ bản ghi cuối của trang trước, có index phù hợp.

Q: Mọi request treo chờ connection trong khi CPU của DB lại thấp. Nguyên nhân thường là gì? (6.4)
A: Cạn connection pool: connection bị giữ mà không làm gì, ví dụ gọi API ngoài trong transaction, bị leak, hoặc tổng pool của các pod vượt max_connections.

Q: Vì sao không nên gọi API bên ngoài trong một transaction DB? (6.4)
A: Transaction giữ connection suốt lúc chờ API. API chậm là pool cạn và các request khác bị treo. Nên gọi trước hoặc sau transaction, hay dùng outbox.

## 7. Reporting & Data Pipeline

Q: Dashboard, kế toán và app mobile ra ba con số doanh thu khác nhau. Nguyên nhân gốc là gì? (7.1)
A: "Doanh thu" không có một định nghĩa chung: tip, giảm giá, refund, ngày tính, múi giờ. Mỗi nơi tự viết công thức riêng.

Q: Làm sao để mọi báo cáo ra cùng một con số? (7.1)
A: Định nghĩa từng chỉ số một lần và được các bên duyệt, tính ở một nơi duy nhất (semantic/metric layer), mọi màn hình đọc từ đó.

Q: Vì sao không nên chạy báo cáo nặng trên cùng DB với giao dịch? (7.2)
A: Báo cáo quét rất nhiều dữ liệu, giành CPU và connection nên làm giao dịch chậm. Nhu cầu của OLTP và OLAP khác nhau, cần tách ra.

Q: Nêu một cách làm báo cáo tháng nhanh hơn mà không phải quét hàng triệu dòng mỗi lần xem. (7.2)
A: Tính sẵn (pre-aggregate), ví dụ bảng tổng theo ngày cập nhật dần, báo cáo tháng chỉ cộng khoảng 30 dòng. Cũng có thể dùng warehouse riêng.

Q: ETL ban đêm fail mà hai tuần sau mới có người biết. Thiếu những gì? (7.3)
A: Thiếu theo dõi kết quả: cron chỉ biết đã chạy, không biết có thành công. Cần cảnh báo khi fail hoặc không chạy đúng giờ, và kiểm tra chất lượng dữ liệu như số dòng, tổng tiền.

Q: Làm sao để chạy lại pipeline của một ngày mà dữ liệu không bị nhân đôi? (7.3)
A: Làm pipeline idempotent: xóa rồi ghi lại toàn bộ phần dữ liệu của ngày đó, hoặc MERGE/upsert theo khóa, thay vì INSERT thêm.

## 8. API Gateway & Integration

Q: Một service phụ như "gợi ý sản phẩm" bị chậm làm sập cả site. Nên gọi service không quan trọng thế nào? (8.1)
A: Coi nó là tùy chọn: timeout rất ngắn, có circuit breaker, lỗi thì bỏ qua và hiển thị mặc định. Có thể tính trước và cache.

Q: Vì sao retry không giới hạn lại làm sự cố nặng thêm? (8.1)
A: Hệ thống đang quá tải mà retry làm số request tăng gấp nhiều lần. Cần giới hạn số lần, có backoff và jitter.

Q: Load shedding là gì? (8.1)
A: Khi quá tải thì chủ động từ chối nhanh một phần request, ưu tiên giữ phần quan trọng như checkout, thay vì nhận hết rồi tất cả cùng chậm và chết.

Q: Cache stampede là gì? (8.2)
A: Một key nóng hết hạn, rất nhiều request cùng cache miss và cùng chạy query nặng, làm DB quá tải.

Q: Nêu một cách chống cache stampede. (8.2)
A: Chỉ cho một request tính lại, các request khác chờ hoặc dùng giá trị cũ (single-flight, stale-while-revalidate). Thêm độ lệch ngẫu nhiên cho TTL, nạp cache trước sau deploy.

Q: Đối tác đổi "delivered" thành "DELIVERED" và hệ thống sai suốt 9 ngày không ai biết. Nên thiết kế phần tích hợp thế nào? (8.3)
A: Có lớp adapter dịch dữ liệu đối tác sang model của mình (anti-corruption layer). Gặp giá trị lạ thì báo lỗi và cảnh báo, không âm thầm bỏ qua. Theo dõi cả chỉ số nghiệp vụ.

Q: Một đối tác gọi API quá nhiều làm mọi khách khác bị chậm. Giải quyết thế nào? (8.4)
A: Rate limit theo từng client/tenant, vượt thì trả 429 kèm Retry-After, và giới hạn số request đồng thời. Nên cho đối tác webhook hoặc API lấy phần thay đổi thay vì gọi liên tục.

## 9. Distributed System

Q: Vì sao lock Redis có TTL không bảo đảm chỉ một worker chạy? (9.1)
A: Worker giữ lock có thể bị treo quá TTL, lock hết hạn và worker khác lấy được. Worker cũ tỉnh dậy vẫn tưởng mình giữ lock và ghi tiếp.

Q: Fencing token hoạt động thế nào? (9.1)
A: Mỗi lần cấp lock kèm một số tăng dần, lệnh ghi phải mang số đó. Nơi lưu dữ liệu từ chối số cũ hơn số lớn nhất đã thấy, nên worker cũ không ghi được.

Q: Vì sao không nên dùng giờ của từng máy để quyết định bản ghi nào mới hơn? (9.2)
A: Đồng hồ các máy lệch nhau và có thể nhảy, nên bản cũ có thể đè bản mới. Nên dùng version hoặc số thứ tự tăng dần do DB cấp.

Q: Cluster 3 node vì sao không được restart 2 node cùng lúc? (9.3)
A: Cần đa số (2 trên 3) để có quorum. Mất 2 node là mất quorum, cluster từ chối ghi. Phải nâng cấp từng node và chờ node đó khỏe lại.

## 10. Xây dựng Payment Gateway

Q: Tokenization giúp thu hẹp phạm vi PCI như thế nào? (10.1)
A: Số thẻ đi thẳng vào một kho riêng (vault) và đổi thành token. Các service khác chỉ thấy token nên không chạm số thẻ, không nằm trong phạm vi PCI.

Q: User đóng tab giữa lúc nhập OTP 3-D Secure, giao dịch treo "đang xử lý" mãi. Thiết kế thế nào để tránh? (10.2)
A: Lưu trạng thái giao dịch bền trong DB (state machine) có thời hạn, không gắn vào một request hay redirect. Có job quét giao dịch quá hạn để hỏi lại kết quả hoặc hủy và nhả tiền đang giữ.

Q: Soft decline và hard decline khác nhau thế nào, và loại nào được retry? (10.3)
A: Soft decline là lỗi tạm thời như timeout, ngân hàng bận, có thể retry có giới hạn. Hard decline như thẻ mất cắp, gian lận, tài khoản đóng thì không được retry.

## 11. Banking

Q: A chuyển cho B và B chuyển cho A cùng lúc thì bị deadlock. Vì sao, và tránh thế nào? (11.1)
A: Mỗi transaction khóa một tài khoản rồi chờ tài khoản kia. Luôn khóa theo cùng một thứ tự, ví dụ id nhỏ trước.

Q: Bút toán kép (double-entry) bảo đảm điều gì? (11.1)
A: Mỗi giao dịch ghi cả Nợ và Có trong cùng một transaction và tổng luôn bằng 0, nên sổ luôn cân, tiền không tự sinh ra hay mất đi.

Q: Vì sao ngân hàng cần "ngày sổ" (business date) tách khỏi giờ đồng hồ? (11.2)
A: Để biết chắc giao dịch gần nửa đêm thuộc ngày nào và tính lãi, sao kê theo số dư cuối ngày sổ. Batch chạy trễ hay chạy lại vẫn ra cùng kết quả.

Q: Chuyển tiền liên ngân hàng bị timeout thì app nên hiển thị gì cho khách, và vì sao? (11.3)
A: Hiển thị "đang xử lý", không báo thất bại, vì chưa biết kết quả. Báo thất bại thì khách chuyển lại và có thể mất tiền hai lần. Hệ thống tự hỏi lại kết quả.

## 12. SSO

Q: Vì sao không nên dùng email làm khóa để tự liên kết tài khoản khi đăng nhập bằng Google, Facebook? (12.1)
A: Email có thể đổi và không phải nhà cung cấp nào cũng xác minh. Kẻ xấu có thể tạo tài khoản với email của nạn nhân rồi chiếm tài khoản. Nên định danh bằng cặp (issuer, subject).

Q: Nhân viên nghỉ việc đã bị khóa ở hệ thống SSO mà vẫn vào được các app. Vì sao? (12.2)
A: Mỗi app tự giữ session riêng và không được báo khi tài khoản gốc bị khóa. Cần back-channel logout, session ngắn có kiểm tra lại với IdP, và tự động thu hồi quyền (SCIM).

Q: Tài khoản "break-glass" dùng để làm gì? (12.3)
A: Là tài khoản admin cục bộ dự phòng, có MFA và được cất kỹ, dùng để vào hệ thống khi SSO bị chết.

## 13. Real-time Chat

Q: Mạng chập chờn làm tin nhắn bị gửi lại và hiện hai lần. Chống trùng thế nào? (13.1)
A: Client tạo ID duy nhất cho mỗi tin, server đặt UNIQUE theo ID đó. Gửi lại thì server nhận ra và trả ack cũ, không tạo tin mới.

Q: Nên sắp xếp tin nhắn trong hội thoại theo gì, và khi kết nối lại thì lấy tin bị thiếu thế nào? (13.1)
A: Theo số thứ tự (seq) do server cấp cho từng hội thoại, không theo giờ của client. Khi kết nối lại, client gửi seq cuối đã nhận để lấy các tin sau đó.

Q: Tăng từ 1 lên 4 node WebSocket thì A nhắn mà B không nhận được. Vì sao, và sửa thế nào? (13.2)
A: Mỗi node chỉ biết các kết nối của mình, A và B nằm ở hai node khác nhau. Dùng Pub/Sub chung như Redis hay NATS để các node chuyển tin cho nhau.

Q: Mỗi lần deploy thì 100.000 client cùng kết nối lại và làm sập server. Giảm thế nào? (13.2)
A: Ngắt kết nối từ từ theo đợt (graceful drain) thay vì cùng lúc, client kết nối lại có backoff và jitter, server giới hạn tốc độ kết nối.

Q: Fan-out on write và fan-out on read khác nhau thế nào, và nhóm lớn nên dùng loại nào? (13.3)
A: On write ghi một bản cho từng người nhận, hợp với chat nhỏ. On read lưu tin một lần, người dùng đọc từ hội thoại, hợp với nhóm lớn.

Q: Số tin chưa đọc nên tính thế nào để không bị lệch? (13.3)
A: Suy ra từ số thứ tự: seq cuối của hội thoại trừ seq mà người đó đã đọc tới, không dùng bộ đếm cộng trừ.

## Phụ lục: monitoring và postmortem

Q: Kể bốn tín hiệu vàng (golden signals) khi giám sát một service. (Phụ lục A)
A: Latency (độ trễ), traffic (lưu lượng), errors (lỗi), saturation (mức bão hòa tài nguyên).

Q: Invariant job là gì? Cho một ví dụ. (Phụ lục A)
A: Là query chạy định kỳ để kiểm tra điều không bao giờ được xảy ra, kết quả phải bằng 0. Ví dụ đơn bị charge thành công hơn một lần, tồn kho âm.

Q: Một alert tốt phải cho người trực biết điều gì? (Phụ lục A)
A: Ảnh hưởng tới ai và phải làm gì tiếp theo (có runbook). Alert không dẫn tới hành động nào thì nên xóa.

Q: Vì sao "nhắc team cẩn thận hơn" không đủ làm action item sau sự cố? (Phụ lục B)
A: Nó dựa vào trí nhớ con người nên lỗi sẽ quay lại. Cần ít nhất một việc khiến lỗi không thể xảy ra (constraint, thiết kế) hoặc bị bắt tự động trước production (test, CI).
