//! Explicit unsupported platform transport.

use super::TransportError;
use std::sync::atomic::AtomicBool;

pub struct PipeConnection;

impl PipeConnection {
    pub fn read_exact(&self, _: &mut [u8], _: Option<&AtomicBool>) -> Result<(), TransportError> {
        Err(TransportError::Unsupported)
    }
    pub fn read_some(&self, _: &mut [u8], _: Option<&AtomicBool>) -> Result<usize, TransportError> {
        Err(TransportError::Unsupported)
    }
    pub fn write_all(&self, _: &[u8]) -> Result<(), TransportError> {
        Err(TransportError::Unsupported)
    }
    pub fn client_pid(&self) -> Result<u32, TransportError> {
        Err(TransportError::Unsupported)
    }
}

pub struct PipeServer;

impl PipeServer {
    pub fn create(_: &str) -> Result<Self, TransportError> {
        Err(TransportError::Unsupported)
    }
    pub fn name(&self) -> &str {
        ""
    }
    pub fn accept(&self, _: &AtomicBool) -> Result<PipeConnection, TransportError> {
        Err(TransportError::Unsupported)
    }
    pub fn disconnect(&self) {}
}

pub fn connect_client(_: &str) -> Result<PipeConnection, TransportError> {
    Err(TransportError::Unsupported)
}

pub fn generate_token() -> Result<[u8; 32], TransportError> {
    Err(TransportError::Unsupported)
}
