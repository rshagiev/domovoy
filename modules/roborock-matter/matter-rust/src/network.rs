use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use rs_matter::{
    Matter,
    crypto::Crypto,
    dm::{
        clusters::gen_diag::{NetifDiag, NetifInfo},
        networks::{NetChangeNotif, unix::UnixNetifs},
    },
    error::{Error, ErrorCode},
    stack::{
        mdns::Mdns,
        net::{
            NetSocket, NetStack,
            std::{StdNetSocket, StdNetStack},
        },
    },
    transport::network::{
        NetworkMulticast,
        mdns::{
            MDNS_IPV4_BROADCAST_ADDR, MDNS_IPV6_BROADCAST_ADDR, MDNS_PORT,
            builtin::{BuiltinMdns, Host},
        },
    },
};

pub struct Lan {
    name: String,
    address: Ipv6Addr,
}

impl Lan {
    pub fn new(address: Ipv6Addr) -> Result<Self, Error> {
        let interface = UnixNetifs
            .get()?
            .into_iter()
            .find(|interface| interface.operational && interface.ipv6addrs.contains(&address))
            .ok_or(ErrorCode::NoNetworkInterface)?;
        Ok(Self {
            name: interface.name,
            address,
        })
    }
}

impl NetifDiag for Lan {
    fn netifs(&self, emit: &mut dyn FnMut(&NetifInfo) -> Result<(), Error>) -> Result<(), Error> {
        for mut interface in UnixNetifs.get()? {
            if interface.name == self.name && interface.ipv6addrs.contains(&self.address) {
                interface
                    .ipv6addrs
                    .retain(|address| *address == self.address);
                emit(&interface.to_netif_info())?;
            }
        }
        Ok(())
    }
}

impl NetChangeNotif for Lan {
    async fn wait_changed(&self) {
        UnixNetifs.wait_changed().await;
    }
}

pub struct LanSockets(pub SocketAddrV6);

impl NetStack for LanSockets {
    type Socket<'a> = StdNetSocket;

    async fn bind(
        &self,
        address: SocketAddr,
        ipv4_interface: Ipv4Addr,
        ipv6_interface: u32,
    ) -> Result<Self::Socket<'_>, Error> {
        let operational = address.port() == self.0.port();
        let bound = if operational {
            SocketAddr::V6(self.0)
        } else {
            address
        };
        let socket = StdNetStack::new()
            .bind(bound, ipv4_interface, ipv6_interface)
            .await?;
        if operational {
            log::info!("Matter vacuum ready on {bound}");
        }
        Ok(socket)
    }
}

pub struct RoborockMdns(pub BuiltinMdns);

impl Mdns for RoborockMdns {
    async fn run<C: Crypto, S: NetStack>(
        &mut self,
        matter: &Matter<'_>,
        crypto: &C,
        stack: &S,
        _mac: &[u8],
        ipv4: Ipv4Addr,
        ipv6: &[Ipv6Addr],
        interface: u32,
    ) -> Result<(), Error> {
        let mut socket = stack
            .bind(
                SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, MDNS_PORT, 0, 0).into(),
                ipv4,
                interface,
            )
            .await?;
        let (send, receive, mut multicast) = socket.split();
        let ipv4 = (!ipv4.is_unspecified()).then_some(ipv4);
        if ipv4.is_some() {
            multicast.join(IpAddr::V4(MDNS_IPV4_BROADCAST_ADDR)).await?;
        }
        multicast.join(IpAddr::V6(MDNS_IPV6_BROADCAST_ADDR)).await?;
        self.0
            .run(
                send,
                receive,
                &Host {
                    hostname: "kn1012-roborock-s7",
                    ip: Ipv4Addr::UNSPECIFIED,
                    ipv6,
                },
                ipv4,
                Some(interface),
                matter,
                crypto,
            )
            .await
    }
}
