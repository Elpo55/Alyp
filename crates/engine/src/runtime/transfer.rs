use super::Runtime;
use anyhow::{Result, ensure};
use ort::{AsPointer, environment::Environment, value::Tensor};
use std::ptr;

pub(crate) struct Transfer {
    pub tensor: Tensor<f32>,
    direct: Option<Environment>,
}

impl Transfer {
    pub fn new(runtime: &Runtime, tensor: Tensor<f32>) -> Self {
        Self {
            tensor,
            direct: Some(runtime.env.clone()),
        }
    }

    pub fn write(&mut self, source: &Tensor<f32>) -> Result<()> {
        ensure!(
            source.dtype() == self.tensor.dtype(),
            "Tensor shapes differ"
        );
        if let Some(env) = &self.direct {
            let from = source.ptr();
            let mut to = self.tensor.ptr();
            let result = unsafe {
                ort::Error::result_from_status((ort::api().CopyTensors)(
                    env.ptr().cast_mut(),
                    &from,
                    &mut to,
                    ptr::null_mut(),
                    1,
                ))
            };
            if result.is_ok() {
                return Ok(());
            }
            self.direct = None;
        }
        source.copy_into(&mut self.tensor)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ort::memory::Allocator;

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn copies_and_fallbacks_reuse_the_same_allocation() -> Result<()> {
        let runtime = crate::test_support::runtime()?;
        let data = Tensor::new(&Allocator::default(), [1usize, 3])?;
        let ptr = data.data_ptr();
        let mut transfer = Transfer::new(&runtime, data);
        for n in 0..4 {
            if n == 2 {
                transfer.direct = None;
            }
            let values = vec![n as f32, 0.125, -10.0];
            transfer.write(&Tensor::from_array(([1usize, 3], values.clone()))?)?;
            assert_eq!(transfer.tensor.data_ptr(), ptr);
            assert_eq!(transfer.tensor.try_extract_tensor::<f32>()?.1, values);
        }
        let wrong = Tensor::from_array(([1usize, 2], vec![1.0, 2.0]))?;
        assert!(transfer.write(&wrong).is_err());
        Ok(())
    }
}
