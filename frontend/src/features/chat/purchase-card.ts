import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, Purchase } from '../../protocol/models.js';
import { currency, maskCard } from '../../presentation/format.js';
import { h } from '../../components/dom.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { icon } from '../../components/icons.js';
import { button, pill } from '../../components/ui.js';
/** The buttons under a quote, which take only a press that was meant for it: the chat scrolls as it's written, and a yes makes way for the next. */
function answers(purchase: DeepReadonly<Purchase>, where: string, ...buttons: HTMLElement[]): HTMLElement {
    const row = h('div', { class: 'purchase-actions' }, ...buttons);
    onlyWhenMeant(row, `purchase ${purchase.id} ${purchase.revision} ${purchase.total} ${purchase.state} in ${where}`);
    return row;
}
/** `where` it's shown: the same one can be in two places at once. */
export function purchaseCard(ctx: AppContext, purchase: DeepReadonly<Purchase>, where = 'chat'): HTMLElement {
    const method = ctx.state.providers.flatMap((provider) => provider.methods).find((item) => item.id === purchase.methodId);
    const methods = ctx.state.providers.flatMap((provider) => provider.methods);
    const select = h('select', { 'aria-label': 'Payment method', disabled: !['proposed', 'approved'].includes(purchase.state) }, ...methods.map((item) => h('option', { value: item.id, selected: item.id === purchase.methodId }, `${maskCard(item)} · ${item.fee === 0 ? 'No added fee' : `${currency(item.fee)} fee`}`)));
    select.addEventListener('change', () => { void ctx.run({ type: 'purchase.method', id: purchase.id, methodId: select.value }); });
    const card = h('article', { class: 'purchase-card', 'aria-label': 'Purchase review', 'data-payment-state': purchase.state }, h('header', {}, h('span', { class: 'row-icon' }, icon('cart', 20)), h('div', { class: 'row-copy' }, h('strong', {}, 'Review before buying'), h('span', { class: 'muted text-small' }, purchase.merchant)), pill(purchase.reviewState === 'changed' ? 'Quote changed' : purchase.state === 'proposed' ? 'Approval needed' : purchase.state, purchase.state === 'unknown' ? 'warning' : '')), h('div', { class: 'purchase-items' }, ...purchase.items.map((item) => h('div', { class: 'purchase-item' }, h('div', { class: 'bag-thumb', 'aria-hidden': 'true' }, icon('briefcase', 30)), h('div', { class: 'row-copy' }, h('strong', {}, item.name), h('span', { class: 'muted text-small' }, `${item.variant} · Quantity ${item.quantity}`)), h('strong', {}, currency(item.price * item.quantity))))), h('dl', { class: 'review-details' }, h('dt', {}, 'Deliver to'), h('dd', {}, purchase.address), h('dt', {}, 'Contact'), h('dd', {}, purchase.contact), h('dt', {}, 'Shipping'), h('dd', {}, `${purchase.shipping}\n${purchase.estimate}`), h('dt', {}, 'Payment'), h('dd', {}, method ? maskCard(method) : 'Choose a secure payment route', select), h('dt', {}, 'Add-ons'), h('dd', {}, purchase.addOns), h('dt', {}, 'Cancellation'), h('dd', {}, purchase.cancellation)), h('div', { class: 'purchase-totals' }, h('div', {}, h('span', {}, 'Items'), h('span', {}, currency(purchase.subtotal))), h('div', {}, h('span', {}, 'Shipping'), h('span', {}, currency(purchase.shippingCost))), h('div', {}, h('span', {}, 'Taxes & fees'), h('span', {}, currency(purchase.tax + purchase.fees))), h('div', { class: 'total-line' }, h('strong', {}, 'Total'), h('strong', {}, currency(purchase.total)))), h('p', { class: 'tiny muted purchase-limit' }, `Daily limit ${currency(ctx.state.spendingLimit)} · ${currency(ctx.state.spendingLimit - ctx.state.spentToday)} remaining · checked from current adapter state`));
    if (purchase.state === 'proposed')
        card.append(answers(purchase, where, button(`Approve ${currency(purchase.total)}`, () => { void ctx.run({ type: 'purchase.approve', id: purchase.id, revision: purchase.revision, total: purchase.total }); }, { variant: 'primary' }), button('Decline', () => { void ctx.run({ type: 'purchase.decline', id: purchase.id }); }, { variant: 'ghost' })));
    if (purchase.state === 'approved')
        card.append(h('div', { class: 'notice good-notice' }, icon('shield', 16), 'Only this exact quote is approved.'), answers(purchase, where, button('Submit sample order once', () => { void ctx.run({ type: 'purchase.submit', id: purchase.id }); }, { variant: 'primary' }), button('Simulate price +$5', () => { void ctx.run({ type: 'purchase.requote', id: purchase.id, total: Math.round((purchase.total + 5) * 100) / 100 }); }, { variant: 'ghost' })));
    if (purchase.state === 'submitted')
        card.append(h('div', { class: 'notice', role: 'status' }, icon('run', 18), 'Submitting once. Waiting for the outcome.'));
    if (purchase.state === 'confirmed')
        card.append(h('div', { class: 'notice good-notice' }, icon('check', 18), 'Sample order confirmed · one order, verified against the sample confirmation page.'), button('Review cancellation options', () => ctx.dialogs.open('Cancellation & returns', h('div', { class: 'stack' }, h('p', {}, purchase.cancellation), h('p', { class: 'muted' }, 'This was a sample order. A live cancellation or refund would show the merchant’s current terms, then request fresh confirmation before changing anything.'), button('Open browser takeover', () => ctx.navigate('browser'), { variant: 'primary' }))), { variant: 'link' }));
    if (purchase.state === 'unknown' || purchase.state === 'merchant-declined')
        card.append(h('div', { class: 'notice warning-notice' }, icon('warning', 20), h('p', {}, purchase.state === 'unknown' ? 'Payment outcome unknown. Do not retry — you could pay twice. Take over and check the merchant’s orders first.' : 'The merchant declined the payment. The task has stopped. Enter payment details only on the merchant’s secure page.')), button('Take over and check', () => { void ctx.run({ type: 'browser.takeover', id: purchase.taskId }); ctx.navigate('browser'); }, { icon: 'browser', variant: 'primary' }));
    if (purchase.state === 'denied')
        card.append(h('div', { class: 'notice' }, icon('stop', 18), 'Declined. Nothing was submitted.'));
    card.append(h('footer', { class: 'tiny muted' }, 'Scripted review · fictional merchant and contact · no real payment'));
    return card;
}
