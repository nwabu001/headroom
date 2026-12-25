//! What the agent and the controller say to each other, and the parts of virtax's own protocol they speak.
#![allow(clippy::all, missing_docs)]

pub mod headroom {
    tonic::include_proto!("headroom");
}

pub mod virtax {
    pub mod cluster {
        tonic::include_proto!("virtax.cluster");
    }
    pub mod init {
        tonic::include_proto!("virtax.init");
    }
    pub mod machine {
        tonic::include_proto!("virtax.machine");
    }
}
