use pnet::datalink::{self, Channel::Ethernet, NetworkInterface};
use pnet::packet::ethernet::{EtherTypes, EthernetPacket};
use pnet::packet::icmp::IcmpPacket;
use pnet::packet::ip::{IpNextHeaderProtocol, IpNextHeaderProtocols};
use pnet::packet::ipv4::Ipv4Packet;
use pnet::packet::ipv6::Ipv6Packet;
use pnet::packet::tcp::{TcpFlags, TcpPacket};
use pnet::packet::udp::UdpPacket;
use pnet::packet::Packet;
use std::env;
use std::error::Error;

// Liệt kê toàn bộ card mạng đang có trên máy kèm địa chỉ MAC và IP
fn list_interfaces() {
    println!("Danh sach card mang kha dung:\n");
    for (idx, iface) in datalink::interfaces().iter().enumerate() {
        let mac = iface
            .mac
            .map(|m| m.to_string())
            .unwrap_or_else(|| "N/A".to_string());
        let ips: Vec<String> = iface.ips.iter().map(|ip| ip.to_string()).collect();
        println!("  [{idx}] {} | MAC={mac} | IPs={:?}", iface.name, ips);
    }
}

// Chuyển bitmask cờ TCP (u8) sang chuỗi dễ đọc như tcpdump (SYN, ACK, PSH, FIN, RST)
fn format_tcp_flags(flags: u8) -> String {
    let mut parts = Vec::new();
    if flags & TcpFlags::SYN != 0 {
        parts.push("SYN");
    }
    if flags & TcpFlags::ACK != 0 {
        parts.push("ACK");
    }
    if flags & TcpFlags::PSH != 0 {
        parts.push("PSH");
    }
    if flags & TcpFlags::FIN != 0 {
        parts.push("FIN");
    }
    if flags & TcpFlags::RST != 0 {
        parts.push("RST");
    }
    if parts.is_empty() {
        "NONE".to_string()
    } else {
        parts.join(",")
    }
}

// Giải mã tầng Giao vận (L4: TCP / UDP / ICMP) từ payload của gói IPv4 hoặc IPv6
fn handle_transport(
    l3_label: &str,
    src_ip: &str,
    dst_ip: &str,
    proto: IpNextHeaderProtocol,
    payload: &[u8],
    pkt_num: u64,
) {
    match proto {
        IpNextHeaderProtocols::Tcp => {
            if let Some(tcp) = TcpPacket::new(payload) {
                let flags = format_tcp_flags(tcp.get_flags());
                println!(
                    "[#{pkt_num:05}] {l3_label} TCP  {src_ip}:{} -> {dst_ip}:{} | flags=[{flags}] | payload={} B",
                    tcp.get_source(),
                    tcp.get_destination(),
                    tcp.payload().len()
                );
            }
        }
        IpNextHeaderProtocols::Udp => {
            if let Some(udp) = UdpPacket::new(payload) {
                println!(
                    "[#{pkt_num:05}] {l3_label} UDP  {src_ip}:{} -> {dst_ip}:{} | len={} B",
                    udp.get_source(),
                    udp.get_destination(),
                    udp.get_length()
                );
            }
        }
        IpNextHeaderProtocols::Icmp => {
            if let Some(icmp) = IcmpPacket::new(payload) {
                println!(
                    "[#{pkt_num:05}] {l3_label} ICMP {src_ip} -> {dst_ip} | type={} code={}",
                    icmp.get_icmp_type().0,
                    icmp.get_icmp_code().0
                );
            }
        }
        other => {
            println!(
                "[#{pkt_num:05}] {l3_label} PROTO({}) {src_ip} -> {dst_ip} | {} B",
                other.0,
                payload.len()
            );
        }
    }
}

// Giải mã từ khung Ethernet L2 đi sâu xuống L3 -> L4
fn handle_ethernet_frame(frame: &[u8], pkt_num: u64) {
    let Some(eth) = EthernetPacket::new(frame) else {
        return;
    };

    match eth.get_ethertype() {
        EtherTypes::Ipv4 => {
            if let Some(ipv4) = Ipv4Packet::new(eth.payload()) {
                handle_transport(
                    "IPv4",
                    &ipv4.get_source().to_string(),
                    &ipv4.get_destination().to_string(),
                    ipv4.get_next_level_protocol(),
                    ipv4.payload(),
                    pkt_num,
                );
            }
        }
        EtherTypes::Ipv6 => {
            if let Some(ipv6) = Ipv6Packet::new(eth.payload()) {
                handle_transport(
                    "IPv6",
                    &ipv6.get_source().to_string(),
                    &ipv6.get_destination().to_string(),
                    ipv6.get_next_header(),
                    ipv6.payload(),
                    pkt_num,
                );
            }
        }
        EtherTypes::Arp => {
            println!(
                "[#{pkt_num:05}] L2   ARP  {} -> {} | {} B",
                eth.get_source(),
                eth.get_destination(),
                eth.payload().len()
            );
        }
        other => {
            println!(
                "[#{pkt_num:05}] L2   ETH(0x{:04x}) {} -> {} | {} B",
                other.0,
                eth.get_source(),
                eth.get_destination(),
                eth.payload().len()
            );
        }
    }
}

// Mở kênh bắt gói tin L2 trên card mạng được chọn (theo tên hoặc chỉ số index)
fn run_sniffer(iface_arg: &str) -> Result<(), Box<dyn Error>> {
    let interfaces = datalink::interfaces();
    let iface: NetworkInterface = if let Ok(idx) = iface_arg.parse::<usize>() {
        interfaces
            .into_iter()
            .nth(idx)
            .ok_or_else(|| format!("Khong tim thay card mang o vi tri [{idx}]"))?
    } else {
        interfaces
            .into_iter()
            .find(|i| i.name == iface_arg)
            .ok_or_else(|| format!("Khong tim thay card mang ten '{iface_arg}'"))?
    };

    println!("[SNIFFER] Dang mo kenh L2 tren '{}'...", iface.name);

    let (_, mut rx) = match datalink::channel(&iface, Default::default())? {
        Ethernet(tx, rx) => (tx, rx),
        _ => return Err("Chi ho tro card mang Ethernet (L2)".into()),
    };

    println!("[SNIFFER] Dang bat goi tin (nhan Ctrl+C de dung)...\n");

    let mut pkt_num: u64 = 0;
    loop {
        match rx.next() {
            Ok(frame) => {
                pkt_num += 1;
                handle_ethernet_frame(frame, pkt_num);
            }
            Err(e) => eprintln!("[SNIFFER ERR] Loi doc frame: {e}"),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("list");

    match mode {
        "list" => list_interfaces(),
        "sniff" => {
            let iface = args
                .get(1)
                .map(String::as_str)
                .ok_or("Thieu ten hoac index card mang! Chay 'cargo run -- list' de xem.")?;
            run_sniffer(iface)?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Liet ke card mang : cargo run -- list");
            println!("  2) Bat goi tin L2    : cargo run -- sniff <index_hoac_ten_card>");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// # 1. Xem danh sách card mạng và lấy số index (ví dụ: 0, 1, 2...)
// cargo run -- list

// # 2. Bắt gói tin trực tiếp trên card mạng số 0 (nhớ chạy với quyền Admin / sudo)
// cargo run -- sniff 0
