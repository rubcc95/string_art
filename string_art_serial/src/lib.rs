use string_art_core::executor::{Executor, Work};

/// Single-threaded executor. It deliberately accepts non-Send and non-Sync work.
#[derive(Clone, Copy, Debug, Default)]
pub struct SerialExec;

impl<W: Work> Executor<W> for SerialExec {
    #[inline]
    fn execute(&self, len: usize, work: W) -> W::Output {
        work.run(0..len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use string_art_core::executor::{assert_contract, work_fn};

    #[test]
    fn keeps_the_contract() {
        assert_contract(&SerialExec);
    }

    #[test]
    fn accepts_non_send_work_and_output() {
        let value = Rc::new(7);
        let work = work_fn(|_| Some(value.clone()), |left, right| left.or(right));
        let output = SerialExec.execute(1, work);
        assert!(output.is_some_and(|output| Rc::ptr_eq(&output, &value)));
    }
}
