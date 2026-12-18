use embassy_executor::Spawner;
use embassy_net::driver::Driver;
use embassy_net::tcp::{TcpListener, TcpSocket};
use embassy_net::wire::{IpCidr, Ipv4Addr};
use embassy_net::{Runner, Stack, StackStorage, StaticPool};
use embassy_rp::clocks::RoscRng;
use embedded_io_async::Write;
use static_cell::{ConstStaticCell, StaticCell};

pub const MAC: [u8; 6] = [0x02, 0, 0, 0, 0, 1];

#[embassy_executor::task]
async fn net_task(mut runner: Runner<'static>) -> ! {
    runner.run().await
}

pub async fn run(spawner: Spawner, device: &'static mut dyn Driver) -> ! {
    static STORAGE: StaticCell<StackStorage> = StaticCell::new();
    static PACKETS: ConstStaticCell<StaticPool> = ConstStaticCell::new(StaticPool::new());
    let (stack, runner) = Stack::new(STORAGE.init(StackStorage::new()), PACKETS.take(), RoscRng.next_u64());
    let iface = stack.add_iface_borrowed(device).unwrap();
    iface
        .add_ip_addr(IpCidr::new(Ipv4Addr::new(192, 0, 2, 1).into(), 24))
        .unwrap();
    spawner.spawn(net_task(runner).unwrap());

    let mut listener = TcpListener::new(stack).unwrap();
    listener.listen(1234).unwrap();
    let mut rx = [0; 1024];
    let mut tx = [0; 1024];
    let mut buf = [0; 256];
    loop {
        let Ok(token) = listener.accept().await else {
            continue;
        };
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx).unwrap();
        if socket.accept(token).await.is_err() {
            continue;
        }
        while let Ok(n) = socket.read(&mut buf).await {
            if n == 0 || socket.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
    }
}
