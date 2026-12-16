- Nhóm 4: Giao thức IoT, Nhúng & Công nghiệp (MQTT, CoAP, Modbus)
Rất thực dụng nếu kết nối với ESP32, STM32, Orange Pi hoặc thiết bị công nghiệp.
mini-mqtt-broker (tokio + bytes): Tự viết MQTT v3.1.1 Broker xử lý các gói CONNECT, PUBLISH, SUBSCRIBE, PINGREQ, hỗ trợ QoS 0/1 và khớp topic wildcard (+, #) — test trực tiếp bằng mosquitto_pub/mosquitto_sub hoặc ESP32.
coap-udp-server (tokio::net::UdpSocket): Hiện thực CoAP (Constrained Application Protocol — "HTTP thu nhỏ trên UDP") hỗ trợ gói Confirmable/Non-confirmable và cơ chế Observe cho cảm biến.
modbus-tcp-gateway (tokio): Viết Modbus TCP Client/Server (MBAP Header + PDU) hỗ trợ các function code phổ biến (FC03 đọc Holding Registers, FC06/FC16 ghi thanh ghi).

# ---
cargo new mini-mqtt-broker
cd mini-mqtt-broker

- 
cargo new coap-udp-server
cd coap-udp-server

- 
cargo new modbus-tcp-gateway
cd modbus-tcp-gateway