// A site as it's shown.
/**
 * `site` without the port its scheme has anyway: 443 for https, 80 for http.
 * One that names no scheme is https, as every site the agent opens is. Any
 * other port says more, so it stays. Only for showing: what's sent to
 * Hatchling is the site as it gave it.
 */
export function siteShown(site: string): string {
    return site.replace(/^(https:\/\/)?([^/]*):443(?=\/|$)/u, '$1$2').replace(/^(http:\/\/[^/]*):80(?=\/|$)/u, '$1');
}
