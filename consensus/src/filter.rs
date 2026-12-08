use crate::config::Parameters;
use crate::core::ConsensusMessage;
use crate::leader::LeaderElector;
use bytes::Bytes;
use futures::stream::futures_unordered::FuturesUnordered;
use futures::stream::StreamExt as _;
use log::debug;
use network::NetMessage;
use rand::Rng;
use std::net::SocketAddr;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::{sleep, Duration};

pub type FilterInput = (ConsensusMessage, Vec<SocketAddr>);

pub struct Filter;

impl Filter {
    pub fn run(
        mut core: Receiver<FilterInput>,
        mut core_smvba: Receiver<FilterInput>,
        network: Sender<NetMessage>,
        net_smvba: Sender<NetMessage>,
        parameters: Parameters,
        leader_elector: LeaderElector,
        crashed: bool,
    ) {
        tokio::spawn(async move {
            let mut pending = FuturesUnordered::new();
            let mut pending_smvba = FuturesUnordered::new();
            loop {
                tokio::select! {
                    Some(input) = core.recv() => {
                        if crashed {
                            // A crashed node sends no consensus message at all.
                        } else if parameters.block_delay_max > 0 {
                            for input in Self::per_recipient(input) {
                                pending.push(Self::delay(input, parameters.clone(), &leader_elector));
                            }
                        } else {
                            pending.push(Self::delay(input, parameters.clone(), &leader_elector));
                        }
                    },
                    Some(input) = core_smvba.recv() => if !crashed {
                        pending_smvba.push(Self::delay(input, parameters.clone(), &leader_elector))
                    },
                    Some(input) = pending.next() => Self::transmit(input, &network).await,
                    Some(input) = pending_smvba.next() => Self::transmit(input, &net_smvba).await,
                    else => break
                }
            }
        });
    }

    async fn transmit(input: FilterInput, network: &Sender<NetMessage>) {
        let (message, addresses) = input;
        let bytes = bincode::serialize(&message).expect("Failed to serialize core message");
        let net_message = NetMessage(Bytes::from(bytes), addresses);
        if let Err(e) = network.send(net_message).await {
            panic!("Failed to send block through network channel: {}", e);
        }
    }

    // Splits a block broadcast into one message per recipient, so that each recipient
    // gets its own delay.
    fn per_recipient(input: FilterInput) -> Vec<FilterInput> {
        match input {
            (ConsensusMessage::Propose(block), addresses) => addresses
                .into_iter()
                .map(|address| (ConsensusMessage::Propose(block.clone()), vec![address]))
                .collect(),
            input => vec![input],
        }
    }

    async fn delay(input: FilterInput, parameters: Parameters, leader_elector: &LeaderElector) -> FilterInput {
        let (message, _) = &input;
        if let ConsensusMessage::Propose(block) = message {
            // NOTE: Increase the delay here (you can use any value from the 'parameters').
            // Only add network delay for non-fallback block proposals
            if parameters.block_delay_max > 0 {
                let delay = rand::thread_rng().gen_range(0, parameters.block_delay_max + 1);
                sleep(Duration::from_millis(delay)).await;
            } else if parameters.random_ddos
                && rand::thread_rng().gen_bool((parameters.random_ddos_chance as f64) / 100.0)
            {
                sleep(Duration::from_millis(parameters.network_delay)).await;
            } else if parameters.ddos && block.author == leader_elector.get_leader(block.epoch) {
                sleep(Duration::from_millis(parameters.network_delay)).await;
            } else if parameters.unstable_ddos && block.author != leader_elector.get_leader(1) {
                debug!("Delay success {}", block.author);
                sleep(Duration::from_millis(parameters.unstable_delay)).await;
            }
        }
        input
    }
}
