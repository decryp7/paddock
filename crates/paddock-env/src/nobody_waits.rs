//! The one place for an answer that is sent to somebody who may have gone.

use std::sync::mpsc::SendError;

/// Takes the result of `sender.send(..)` where nobody needs to know that it failed: a send on a channel fails only when the receiver is
/// gone, and a receiver that is gone waits for no answer any more. `nobody_waits(tx.send(answer))` says so in one word.
///
/// It is for an answer or a sign, where whoever wanted it may have given up. Work that must be done, or a value that would be lost with the
/// send, is no such case: look at the error there. It takes no other error than a channel's, so nothing else can be hidden behind it.
pub fn nobody_waits<T>(_sent: Result<(), SendError<T>>) {}

#[cfg(test)]
mod tests {
    use super::nobody_waits;

    #[test]
    fn it_takes_the_answer_that_is_heard_and_the_one_that_nobody_waits_for() {
        let (say, answer) = std::sync::mpsc::channel();
        nobody_waits(say.send(1));
        assert_eq!(answer.recv(), Ok(1));
        drop(answer);
        nobody_waits(say.send(2));
    }
}
