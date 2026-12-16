use std::env; // Đọc tham số dòng lệnh (server / read / write)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::io; // Xử lý lỗi EOF khi Client đóng kết nối TCP
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe Modbus TCP
use std::sync::Arc; // Chia sẻ bảng thanh ghi PLC an toàn giữa nhiều kết nối
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // Đọc/ghi khung nhị phân Modbus TCP
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ
use tokio::sync::RwLock; // Khóa đọc/ghi bảng Holding Registers

// Các Function Code (FC) phổ biến trong Modbus
const FC_READ_HOLDING_REGISTERS: u8 = 0x03; // Đọc 1 hoặc nhiều thanh ghi 16-bit (Holding Registers)
const FC_WRITE_SINGLE_REGISTER: u8 = 0x06;  // Ghi giá trị vào 1 thanh ghi 16-bit

// Mã lỗi Exception chuẩn Modbus (trả về khi bit cao nhất của FC = 1: fc | 0x80)
const EX_ILLEGAL_FUNCTION: u8 = 0x01;     // Function Code không được hỗ trợ
const EX_ILLEGAL_DATA_ADDRESS: u8 = 0x02; // Địa chỉ thanh ghi vượt ngoài phạm vi bảng nhớ
const EX_ILLEGAL_DATA_VALUE: u8 = 0x03;   // Số lượng thanh ghi hoặc độ dài gói tin không hợp lệ

const NUM_REGISTERS: usize = 100; // Mô phỏng PLC có 100 Holding Registers (địa chỉ 0..99)

// Cấu trúc 1 khung Modbus TCP hoàn chỉnh: [MBAP Header (7 byte)] + [PDU (Function Code + Data)]
#[derive(Debug)]
struct ModbusFrame {
    transaction_id: u16, // ID phiên do Client sinh ra, Server bắt buộc phản hồi đúng ID này
    protocol_id: u16,    // Luôn là 0x0000 cho giao thức Modbus
    unit_id: u8,         // Địa chỉ thiết bị Slave (quan trọng khi đi qua Gateway sang RS-485)
    pdu: Vec<u8>,        // Protocol Data Unit: byte đầu tiên là Function Code, phần sau là Data
}

impl ModbusFrame {
    // Mã hóa thành mảng byte Big-Endian chuẩn Modbus TCP
    fn encode(&self) -> Vec<u8> {
        // Trường Length trong MBAP = 1 byte Unit ID + độ dài PDU
        let length = (1 + self.pdu.len()) as u16;
        let mut out = Vec::with_capacity(7 + self.pdu.len());
        out.extend_from_slice(&self.transaction_id.to_be_bytes()); // Byte 0..1: Transaction ID
        out.extend_from_slice(&self.protocol_id.to_be_bytes());    // Byte 2..3: Protocol ID (0x0000)
        out.extend_from_slice(&length.to_be_bytes());              // Byte 4..5: Length
        out.push(self.unit_id);                                    // Byte 6: Unit ID
        out.extend_from_slice(&self.pdu);                          // Byte 7..: PDU
        out
    }

    // Đọc và giải mã 1 khung Modbus TCP hoàn chỉnh từ TcpStream
    async fn read_from(stream: &mut TcpStream) -> io::Result<Option<Self>> {
        let mut mbap = [0u8; 7];
        match stream.read_exact(&mut mbap).await {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None), // Đóng kết nối sạch
            Err(e) => return Err(e),
        }

        let transaction_id = u16::from_be_bytes([mbap[0], mbap[1]]);
        let protocol_id = u16::from_be_bytes([mbap[2], mbap[3]]);
        let length = u16::from_be_bytes([mbap[4], mbap[5]]) as usize;
        let unit_id = mbap[6];

        if protocol_id != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Protocol ID khong hop le: {protocol_id} (Modbus yeu cau 0)"),
            ));
        }
        // Length tối thiểu phải là 2 (1 byte Unit ID + ít nhất 1 byte Function Code) và tối đa 254 byte
        if length < 2 || length > 254 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("MBAP Length khong hop le: {length}"),
            ));
        }

        let pdu_len = length - 1; // Trừ đi 1 byte Unit ID đã đọc ở trên
        let mut pdu = vec![0u8; pdu_len];
        stream.read_exact(&mut pdu).await?;

        Ok(Some(Self {
            transaction_id,
            protocol_id,
            unit_id,
            pdu,
        }))
    }
}

// Bộ nhớ thanh ghi của thiết bị PLC/Slave mô phỏng
struct PlcMemory {
    holding_registers: RwLock<Vec<u16>>,
}

impl PlcMemory {
    fn new() -> Self {
        let mut regs = vec![0u16; NUM_REGISTERS];
        // Khởi tạo sẵn vài giá trị cảm biến mẫu (ví dụ: thanh ghi 0 = nhiệt độ * 10, thanh ghi 1 = tốc độ RPM)
        regs[0] = 275;  // 27.5 °C
        regs[1] = 1500; // 1500 RPM
        regs[2] = 220;  // 220 V
        Self {
            holding_registers: RwLock::new(regs),
        }
    }
}

// Xử lý 1 PDU Request và trả về PDU Response (hoặc Exception PDU)
async fn process_pdu(pdu: &[u8], mem: &PlcMemory) -> Vec<u8> {
    let fc = pdu[0];

    match fc {
        // FC03: Read Holding Registers -> Req: [0x03][start_addr (2B)][quantity (2B)]
        FC_READ_HOLDING_REGISTERS => {
            if pdu.len() != 5 {
                return vec![fc | 0x80, EX_ILLEGAL_DATA_VALUE];
            }
            let start_addr = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let quantity = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;

            // Chuẩn Modbus: FC03 cho phép đọc từ 1 đến 125 thanh ghi mỗi lần
            if quantity == 0 || quantity > 125 {
                return vec![fc | 0x80, EX_ILLEGAL_DATA_VALUE];
            }

            let regs = mem.holding_registers.read().await;
            if start_addr + quantity > regs.len() {
                return vec![fc | 0x80, EX_ILLEGAL_DATA_ADDRESS];
            }

            // Resp: [0x03][byte_count = quantity * 2][reg_0 (2B)]...[reg_n (2B)]
            let mut resp = Vec::with_capacity(2 + quantity * 2);
            resp.push(fc);
            resp.push((quantity * 2) as u8);
            for &val in &regs[start_addr..start_addr + quantity] {
                resp.extend_from_slice(&val.to_be_bytes());
            }
            resp
        }

        // FC06: Write Single Register -> Req: [0x06][reg_addr (2B)][reg_val (2B)]
        FC_WRITE_SINGLE_REGISTER => {
            if pdu.len() != 5 {
                return vec![fc | 0x80, EX_ILLEGAL_DATA_VALUE];
            }
            let reg_addr = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let reg_val = u16::from_be_bytes([pdu[3], pdu[4]]);

            let mut regs = mem.holding_registers.write().await;
            if reg_addr >= regs.len() {
                return vec![fc | 0x80, EX_ILLEGAL_DATA_ADDRESS];
            }

            regs[reg_addr] = reg_val;
            println!("[PLC MEM] Ghi Holding Register[{reg_addr}] = {reg_val}");

            // Theo chuẩn Modbus, phản hồi FC06 lặp lại nguyên văn 5 byte PDU Request
            pdu.to_vec()
        }

        // Function Code chưa hỗ trợ -> trả về Exception 0x01 (Illegal Function)
        _ => vec![fc | 0x80, EX_ILLEGAL_FUNCTION],
    }
}

// Chạy Modbus TCP Server (Slave/PLC mô phỏng)
async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    let mem = Arc::new(PlcMemory::new());
    println!("[MODBUS TCP SERVER] Dang lang nghe tai {addr} (100 Holding Registers: 0..99)");
    println!("  Gia tri khoi tao: Reg[0]=275 (27.5C), Reg[1]=1500 (RPM), Reg[2]=220 (V)");

    loop {
        let (mut stream, peer) = listener.accept().await?;
        let mem_ref = Arc::clone(&mem);
        tokio::spawn(async move {
            println!("[MODBUS SERVER] Client ket noi: {peer}");
            while let Ok(Some(req)) = ModbusFrame::read_from(&mut stream).await {
                println!(
                    "[SERVER <- {peer}] tx={} unit={} fc=0x{:02X} pdu={:02X?}",
                    req.transaction_id, req.unit_id, req.pdu[0], req.pdu
                );

                let resp_pdu = process_pdu(&req.pdu, &mem_ref).await;
                let resp = ModbusFrame {
                    transaction_id: req.transaction_id,
                    protocol_id: 0,
                    unit_id: req.unit_id,
                    pdu: resp_pdu,
                };

                if stream.write_all(&resp.encode()).await.is_err() {
                    break;
                }
            }
            println!("[MODBUS SERVER] Client ngat ket noi: {peer}");
        });
    }
}

// Chạy Modbus TCP Client gọi FC03 (Read Holding Registers)
async fn run_client_read(addr: SocketAddr, start: u16, count: u16) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;

    let mut pdu = Vec::with_capacity(5);
    pdu.push(FC_READ_HOLDING_REGISTERS);
    pdu.extend_from_slice(&start.to_be_bytes());
    pdu.extend_from_slice(&count.to_be_bytes());

    let req = ModbusFrame {
        transaction_id: 1,
        protocol_id: 0,
        unit_id: 1,
        pdu,
    };
    stream.write_all(&req.encode()).await?;

    let resp = ModbusFrame::read_from(&mut stream)
        .await?
        .ok_or("Server dong ket noi bat ngo")?;

    let resp_fc = resp.pdu[0];
    if resp_fc & 0x80 != 0 {
        println!("[CLIENT <- EXCEPTION] fc=0x{:02X} code=0x{:02X}", resp_fc & 0x7F, resp.pdu[1]);
        return Ok(());
    }

    let byte_count = resp.pdu[1] as usize;
    println!("[CLIENT <- FC03] Doc thanh cong {} thanh ghi tu dia chi {start}:", byte_count / 2);
    for (i, chunk) in resp.pdu[2..2 + byte_count].chunks_exact(2).enumerate() {
        let val = u16::from_be_bytes([chunk[0], chunk[1]]);
        println!("  HoldingReg[{}] = {}", start as usize + i, val);
    }
    Ok(())
}

// Chạy Modbus TCP Client gọi FC06 (Write Single Register)
async fn run_client_write(addr: SocketAddr, reg_addr: u16, value: u16) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;

    let mut pdu = Vec::with_capacity(5);
    pdu.push(FC_WRITE_SINGLE_REGISTER);
    pdu.extend_from_slice(&reg_addr.to_be_bytes());
    pdu.extend_from_slice(&value.to_be_bytes());

    let req = ModbusFrame {
        transaction_id: 2,
        protocol_id: 0,
        unit_id: 1,
        pdu,
    };
    stream.write_all(&req.encode()).await?;

    let resp = ModbusFrame::read_from(&mut stream)
        .await?
        .ok_or("Server dong ket noi bat ngo")?;

    let resp_fc = resp.pdu[0];
    if resp_fc & 0x80 != 0 {
        println!("[CLIENT <- EXCEPTION] fc=0x{:02X} code=0x{:02X}", resp_fc & 0x7F, resp.pdu[1]);
    } else {
        let echoed_addr = u16::from_be_bytes([resp.pdu[1], resp.pdu[2]]);
        let echoed_val = u16::from_be_bytes([resp.pdu[3], resp.pdu[4]]);
        println!("[CLIENT <- FC06] Da ghi thanh cong HoldingReg[{echoed_addr}] = {echoed_val}");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let default_addr: SocketAddr = "127.0.0.1:15020".parse()?; // Cổng chuẩn là 502; dùng 15020 để tránh cần quyền Admin

    match mode {
        "server" => {
            let bind_addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:15020")
                .parse()?;
            run_server(bind_addr).await?;
        }
        "read" => {
            let start: u16 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            let count: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3);
            run_client_read(default_addr, start, count).await?;
        }
        "write" => {
            let reg: u16 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            let val: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(310);
            run_client_write(default_addr, reg, val).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Server (PLC) : cargo run -- server [127.0.0.1:15020]");
            println!("  2) FC03 Read    : cargo run -- read <start_addr> <count>");
            println!("  3) FC06 Write   : cargo run -- write <reg_addr> <value>");
        }
    }

    Ok(())
}
