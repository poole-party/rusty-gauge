//! Remembers the last selected gauge across power cycles.
//!
//! Uses the first sector of the `nvs` partition as a tiny append-only log of
//! 4-byte records. Saving programs one record (no erase) until the sector is
//! full, so the slow, display-disturbing sector erase happens only once every
//! ~1000 saves. Loading takes the last valid record.
//!
//! This uses esp-storage's NOR-semantics calls (`read_nor`/`write_nor`/`erase`)
//! on purpose: its plain `write` does read-modify-write with a sector erase.

use esp_bootloader_esp_idf::partitions::{self, DataPartitionSubType, PartitionType};
use esp_storage::FlashStorage;
use gauge_core::gauges::GaugeKind;

const SECTOR: u32 = FlashStorage::SECTOR_SIZE;
const RECORD: u32 = 4;
const MAGIC: u8 = 0xA5;
const VERSION: u8 = 1;

pub struct Settings {
    flash: FlashStorage<'static>,
    /// Start of the sector used for records, or `None` if no `nvs` partition was found.
    base: Option<u32>,
    /// Offset of the next free record slot within the sector.
    next: u32,
}

fn encode(kind: GaugeKind) -> [u8; 4] {
    let code = kind.to_u8();
    [MAGIC, VERSION, code, !code]
}

fn decode(r: [u8; 4]) -> Option<GaugeKind> {
    (r[0] == MAGIC && r[1] == VERSION && r[3] == !r[2]).then(|| GaugeKind::from_u8(r[2])).flatten()
}

impl Settings {
    pub fn new(mut flash: FlashStorage<'static>) -> Self {
        let mut table = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
        let base = partitions::read_partition_table(&mut flash, &mut table)
            .ok()
            .and_then(|pt| pt.find_partition(PartitionType::Data(DataPartitionSubType::Nvs)).ok().flatten())
            .filter(|p| p.len() >= SECTOR)
            .map(|p| p.offset());
        if base.is_none() {
            log::warn!("no nvs partition; the selected gauge won't be remembered");
        }
        Self { flash, base, next: 0 }
    }

    /// The saved gauge, if any. Also finds where the next record goes.
    pub fn load(&mut self) -> Option<GaugeKind> {
        let base = self.base?;
        let mut last = None;
        self.next = SECTOR;
        let mut chunk = [0u8; 256];
        'scan: for chunk_off in (0..SECTOR).step_by(chunk.len()) {
            if self.flash.read_nor(base + chunk_off, &mut chunk).is_err() {
                return None;
            }
            for (i, r) in chunk.chunks_exact(RECORD as usize).enumerate() {
                let r: [u8; 4] = r.try_into().unwrap();
                if r == [0xFF; 4] {
                    self.next = chunk_off + i as u32 * RECORD;
                    break 'scan;
                }
                if let Some(kind) = decode(r) {
                    last = Some(kind);
                }
            }
        }
        last
    }

    /// Saves `kind`.
    pub fn save(&mut self, kind: GaugeKind) {
        let Some(base) = self.base else { return };
        if self.next + RECORD > SECTOR {
            if let Err(e) = self.flash.erase(base, base + SECTOR) {
                log::warn!("settings erase failed: {e:?}");
                return;
            }
            self.next = 0;
        }
        if let Err(e) = self.flash.write_nor(base + self.next, &encode(kind)) {
            log::warn!("settings write failed: {e:?}");
        } else {
            self.next += RECORD;
        }
    }
}
