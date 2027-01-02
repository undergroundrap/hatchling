// Which of the app's actions have the agent start on something for the owner,
// or give it words of theirs (WO-041, #612). The broker tells the next such run
// of the files put in the agent's inbox, so each of these waits while a file
// waits for the owner's word. `LiveClient.request` is the one place they all
// pass, and asks here: an action added to the protocol doesn't compile until
// it's said which it is.
import type { UiAction } from './protocol/generated.js';
/**
 * `starts`: the agent begins, or is given something the owner said. `sound`:
 * what's said in a call, which becomes the owner's messages. `no`: neither.
 * Scheduled work, and what the Feed and Ideas pages have written, runs apart,
 * and isn't told of the inbox's files.
 */
export const STARTS: Readonly<Record<UiAction['action'], 'starts' | 'sound' | 'no'>> = {
    send_message: 'starts',
    keep_going: 'starts',
    attach_artifact: 'starts',
    start_call: 'starts',
    call_sound: 'sound',
    new_conversation: 'no',
    stop_run: 'no',
    decide: 'no',
    manage_grants: 'no',
    manage_schedule: 'no',
    change_schedule: 'no',
    invoke_skill: 'no',
    open_artifact: 'no',
    share_artifact: 'no',
    save_file: 'no',
    take_control: 'no',
    return_control: 'no',
    stop_browser: 'no',
    browser_input: 'no',
    keep_signed_in: 'no',
    manage_profiles: 'no',
    manage_sign_ins: 'no',
    manage_goals: 'no',
    manage_memory: 'no',
    manage_said: 'no',
    manage_skills: 'no',
    list_decisions: 'no',
    list_covered: 'no',
    read_usage: 'no',
    set_usage_limits: 'no',
    read_model: 'no',
    read_setup: 'no',
    read_schedule_script: 'no',
    list_schedule_runs: 'no',
    stop_schedule_run: 'no',
    list_schedule_notes: 'no',
    clear_schedule_note: 'no',
    pause: 'no',
    resume: 'no',
    set_away: 'no',
    set_model: 'no',
    set_model_reasoning: 'no',
    switch_model_server: 'no',
    read_feed: 'no',
    manage_suggestions: 'no',
    manage_review: 'no',
    manage_runs: 'no',
    manage_chats: 'no',
    give_code: 'no',
    decline_code: 'no',
    begin_file_in: 'no',
    file_in_part: 'no',
    end_file_in: 'no',
    // It has a run told of a file, and starts none.
    answer_file: 'no',
    stop_speaking: 'no',
    end_call: 'no',
    list_inbox: 'no',
    list_waiting: 'no',
    remove_inbox_file: 'no',
    list_library: 'no',
    begin_file_out: 'no',
    list_folder: 'no',
    file_out_part: 'no',
    remove_library_file: 'no',
};
/** Silence as long as the sound in `data`: the same bytes in base64, each of them zero. */
export function silence(data: string): string {
    return data.replace(/[^=]/gu, 'A');
}
