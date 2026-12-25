- Nhóm 6: Mô hình Tạo sinh Ảnh & Khuếch tán (Diffusion, VAE & Flow Matching)
Hiểu cơ chế tạo ảnh từ nhiễu ngẫu nhiên của Stable Diffusion và Flux.
vae-latent-autoencoder (burn): Huấn luyện Variational Autoencoder (Encoder + Reparameterization Trick + KL Loss + Decoder) để nén ảnh xuống không gian ẩn (Latent Space).
ddpm-noise-scheduler (candle): Cài đặt lịch trình thêm/khử nhiễu DDPM / DDIM và huấn luyện mô hình khuếch tán sinh ảnh đơn giản từ nhiễu Gaussian.
flow-matching-sampler (candle): Hiện thực thuật toán Rectified Flow / Flow Matching (nền tảng của SD3 và Flux) dùng bộ giải ODE (Euler/Midpoint) để giảm số bước sinh ảnh.