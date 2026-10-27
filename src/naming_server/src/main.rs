// SPDX-FileCopyrightText: 2026 SEANERGYS Partners <https://seanergys.eu>
//
// SPDX-License-Identifier: MIT

use seanerbus_client::Connection;
use seanerbus_msg::{message::Message, msg_capnp::ErrorCodeV1};
use seanerbus_schemas::message::Entity;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
struct Services {
    entity: Uuid,
    name: HashMap<String, String>,
}

fn get_matching_entities(
    name: Vec<(String, String)>,
    services: &[Services],
) -> (Vec<Uuid>, Vec<Vec<(String, String)>>) {
    let mut filtered_services = services.to_owned();

    for attr in &name {
        filtered_services.retain(|s| {
            if let Some(v) = s.name.get(&attr.0) {
                if attr.1 == "*" { true } else { *v == attr.1 }
            } else {
                false
            }
        });
    }

    let uuids: Vec<Uuid> = filtered_services.into_iter().map(|s| s.entity).collect();

    let services = services.to_owned();
    let mut resolved_terms: Vec<Vec<(String, String)>> = Vec::new();
    for uuid in &uuids {
        let service = services.iter().find(|x| x.entity == *uuid).unwrap();

        let resolved_terms_for_entity = resolved_terms.push_mut(Vec::new());

        for attr in &name {
            if attr.1 == "*" {
                resolved_terms_for_entity.push((
                    attr.0.to_owned(),
                    service.name.get(&attr.0).unwrap().to_string(),
                ));
            }
        }
    }
    (uuids, resolved_terms)
}

fn get_name_for_entity(entity: Uuid, services: &[Services]) -> Vec<(String, String)> {
    for service in services {
        if service.entity == entity {
            return service
                .name
                .clone()
                .into_iter()
                .collect::<Vec<(String, String)>>();
        }
    }

    Vec::new()
}

fn write_services(services: &[Services]) -> Result<(), Box<dyn std::error::Error>> {
    println!("Writing database to services.json");

    let file = std::fs::File::create("services.json")?;
    serde_json::to_writer_pretty(file, services)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let file = std::fs::File::open("services.json")?;

    let mut services: Vec<Services> = serde_json::from_reader(file)?;

    let url = std::env::args().nth(1).unwrap_or_else(|| "localhost:5398".to_string());
    let mut conn = Connection::new(&url).await?;

    conn.register(Entity(Uuid::from_u64_pair(0, 0x10ca105)))
        .await?;

    let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;

    loop {
        let msg = tokio::select! {
            msg = conn.read_msg() => match msg? {
                Some(msg) => msg,
                None => break,
            },
            Some(_) = sighup.recv() => {
                write_services(&services)?;
                continue;
            },
        };

        match msg.dp_type {
            seanerbus_schemas::message::MessageType::Request => {
                let naming_msg = Message::from_capnp(msg.payload_type, &msg.payload)?;

                match naming_msg {
                    Message::ResolveReqV1(name) => {
                        println!("Resolving: {:?}", name);

                        let (uuids, resolved_terms) = get_matching_entities(name, &services);

                        println!("Resolved To: {:?}, {:?}", uuids, resolved_terms);
                        let (payload_type, payload) =
                            Message::ResolveResV1(uuids, resolved_terms).to_capnp()?;
                        conn.respond_to(&msg, payload_type, &payload).await?;
                    }
                    Message::ReverseResolveReqV1(uuid) => {
                        let (payload_type, payload) =
                            Message::ReverseResolveResV1(get_name_for_entity(uuid, &services))
                                .to_capnp()?;
                        conn.respond_to(&msg, payload_type, &payload).await?;
                    }
                    Message::RegisterResolveReqV1(name, entity) => {
                        if services.iter().any(|service| service.entity == entity) {
                            println!("Can not register {}, already registered!", entity);
                            let (payload_type, payload) =
                                Message::ErrorResV1(1 << 63, "Service already exists!".to_string())
                                    .to_capnp()?;

                            conn.respond_to(&msg, payload_type, &payload).await?;
                        } else {
                            println!("Registered {:?} to {}", name, entity);
                            services.push(Services {
                                entity,
                                name: name.into_iter().collect::<HashMap<String, String>>(),
                            });
                            let (payload_type, payload) =
                                Message::ErrorResV1(ErrorCodeV1::Ok as u64, String::new())
                                    .to_capnp()?;

                            conn.respond_to(&msg, payload_type, &payload).await?;
                        }
                    }
                    Message::UnregisterResolveReqV1(entity) => {
                        if services.iter().any(|service| service.entity == entity) {
                            services.retain(|service| service.entity != entity);

                            println!("Deregistering {}", entity);
                            let (payload_type, payload) =
                                Message::ErrorResV1(ErrorCodeV1::Ok as u64, String::new())
                                    .to_capnp()?;
                            conn.respond_to(&msg, payload_type, &payload).await?;
                        } else {
                            println!("Can not deregister {}, does not exist!", entity);
                            let (payload_type, payload) = Message::ErrorResV1(
                                1 << 63,
                                "No service under that entity to deregister!".to_string(),
                            )
                            .to_capnp()?;

                            conn.respond_to(&msg, payload_type, &payload).await?;
                        }
                    }
                    _ => {
                        panic!(
                            "Got request of type {}  although NamingServiceReqV1 was expected!",
                            msg.payload_type
                        );
                    }
                }
            }
            _ => panic!(
                "Got message of type {:?}, while expecting Req!",
                msg.dp_type
            ),
        }
    }
    Ok(())
}
