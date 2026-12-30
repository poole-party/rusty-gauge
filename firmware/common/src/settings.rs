//! Remembers the active gauge, the hot swap choice, SHIFT SHOW and the two
//! brightness levels across power cycles.
//!
//! Uses the first sector of the `nvs` partition as a tiny append-only log of
//! 4-byte records (see [`gauge_core::saved`]). Saving programs one record (no
//! erase) until the sector is full, so the slow, display-disturbing sector
//! erase happens only once every ~1000 saves; the erase is followed by a
//! record for every setting, so none is lost. Loading takes the last valid
//! record of each kind.
//!
//! This uses esp-storage's NOR-semantics calls (`read_nor`/`write_nor`/`erase`)
//! on purpose: its plain `write` does read-modify-write with a sector erase.

use esp_bootloader_esp_idf::partitions::{self, DataPartitionSubType, PartitionType};
use esp_storage::FlashStorage;
use gauge_core::saved::{Saved, Setting};

const SECTOR: u32 = FlashStorage::SECTOR_SIZE;
const RECORD: u32 = 4;

pub struct Settings {
    flash: FlashStorage<'static>,
    /// Start of the sector used for records, or `None` if no `nvs` partition was found.
    base: Option<u32>,
    /// Offset of the next free record slot within the sector.
    next: u32,
    /// Every setting as saved, to write back after an erase.
    saved: Saved,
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
            log::warn!("no nvs partition; settings won't be remembered");
        }
        Self { flash, base, next: 0, saved: Saved::default() }
    }

    /// The saved settings; nothing where none was saved. Also finds where the
    /// next record goes.
    pub fn load(&mut self) -> Saved {
        let Some(base) = self.base else { return Saved::default() };
        let mut saved = Saved::default();
        self.next = SECTOR;
        let mut chunk = [0u8; 256];
        'scan: for chunk_off in (0..SECTOR).step_by(chunk.len()) {
            if self.flash.read_nor(base + chunk_off, &mut chunk).is_err() {
                return Saved::default();
            }
            for (i, r) in chunk.chunks_exact(RECORD as usize).enumerate() {
                let r: [u8; 4] = r.try_into().unwrap();
                if r == [0xFF; 4] {
                    self.next = chunk_off + i as u32 * RECORD;
                    break 'scan;
                }
                if let Some(setting) = Setting::decode(r) {
                    saved.apply(setting);
                }
            }
        }
        self.saved = saved;
        saved
    }

    /// Saves `setting`. When the sector is full, erases it and writes every
    /// setting back.
    pub fn save(&mut self, setting: Setting) {
        self.saved.apply(setting);
        let Some(base) = self.base else { return };
        if self.next + RECORD > SECTOR {
            if let Err(e) = self.flash.erase(base, base + SECTOR) {
                log::warn!("settings erase failed: {e:?}");
                return;
            }
            self.next = 0;
            let saved = self.saved;
            for record in saved.records() {
                self.write(base, record);
            }
        } else {
            self.write(base, setting);
        }
    }

    /// Writes `setting` into the next free slot.
    fn write(&mut self, base: u32, setting: Setting) {
        if let Err(e) = self.flash.write_nor(base + self.next, &setting.encode()) {
            log::warn!("settings write failed: {e:?}");
        } else {
            self.next += RECORD;
        }
    }
}
