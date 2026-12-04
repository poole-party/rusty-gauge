//! CST820 capacitive touch controller (I2C 0x15). Register layout from
//! Waveshare's driver: 0x02 holds the number of touches, 0x03–0x06 the first
//! touch's X and Y (12 bits each).

use embedded_hal_async::i2c::I2c as _;

use crate::{
    i2c::{I2cError, SharedI2c},
    touch::TouchController,
};

pub struct Cst820 {
    i2c: SharedI2c,
}

impl Cst820 {
    const ADDR: u8 = 0x15;
    const REG_TOUCH_COUNT: u8 = 0x02;

    pub fn new(i2c: SharedI2c) -> Self {
        Self { i2c }
    }

    /// The current touch point, or `None` when nothing is touching. The
    /// controller naps when idle and may not answer, which is an error.
    pub async fn read(&mut self) -> Result<Option<(i32, i32)>, I2cError> {
        let mut b = [0u8; 5];
        self.i2c.write_read(Self::ADDR, &[Self::REG_TOUCH_COUNT], &mut b).await?;
        if b[0] & 0x0F == 0 {
            return Ok(None);
        }
        let x = (((b[1] & 0x0F) as i32) << 8) | b[2] as i32;
        let y = (((b[3] & 0x0F) as i32) << 8) | b[4] as i32;
        Ok(Some((x, y)))
    }
}

impl TouchController for Cst820 {
    type Error = I2cError;

    async fn read(&mut self) -> Result<Option<(i32, i32)>, I2cError> {
        Cst820::read(self).await
    }
}
