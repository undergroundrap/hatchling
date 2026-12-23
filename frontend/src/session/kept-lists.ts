// What Settings shows of the broker's other lists: the skills it found, the
// sites the owner let the agent read, and those they kept signed in. Each may
// not be read yet, or be refused: then nothing is said to be missing from it.
/** Whether a list was read: not yet, read, or couldn't be, or that this install keeps none. One that couldn't be leaves what was last read. */
export type ListView = 'unread' | 'read' | 'failed' | 'off';
export type KeptList = 'skills' | 'sites' | 'signed-in';
export interface KeptListsPort {
    /** How `list` was last read. */
    listed(list: KeptList): ListView;
    /** Reads `list` again: whether it could be. */
    retry(list: KeptList): Promise<boolean>;
}
