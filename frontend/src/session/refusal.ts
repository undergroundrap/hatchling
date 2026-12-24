// Why Hatchling refused a read, as far as a page tells the owner.
/** It isn't this connection's to read, or Hatchling couldn't give it now. */
export type ReadRefusal = 'may-not' | 'could-not';
/** Which of the two the broker's `reason` is. */
export function refusalOf(reason: string): ReadRefusal {
    return reason === 'not_granted' ? 'may-not' : 'could-not';
}
