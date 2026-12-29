#!/usr/bin/env bash
# The live demo's server on AWS. For AWS CloudShell:
#
#   live/aws.sh create   asks for your public key and email, says what it will cost, and makes the server
#   live/aws.sh show     lists everything that was made
#   live/aws.sh delete   deletes that, and nothing else
#
# Everything is tagged project=forklore and is in a network of its own. show and delete look for that
# tag alone, so they neither list nor touch anything else in the account.
set -euo pipefail
export AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1 AWS_PAGER=""

TYPE=m7i-flex.large DISK=60 NAME=forklore
OFF="2027-01-18 12:00:00 UTC"
TAG="{Key=project,Value=$NAME},{Key=Name,Value=$NAME}"
OURS="Name=tag:project,Values=$NAME"

fail() { echo "$*" >&2; exit 1; }
tags() { echo "ResourceType=$1,Tags=[$TAG]"; }
sure() {
    local answer=${YES:-}
    [ -n "$answer" ] || read -r -p "$1 Type yes: " answer
    [ "$answer" = yes ] || fail "Nothing was done."
}

# The ids of our things of one kind, each on its own line. A deleted server stays listed for an hour.
ours() {
    local query found
    case $1 in
        instances) query='Reservations[].Instances[].InstanceId' ;;
        volumes) query='Volumes[].VolumeId' ;;
        key-pairs) query='KeyPairs[].KeyName' ;;
        security-groups) query='SecurityGroups[].GroupId' ;;
        subnets) query='Subnets[].SubnetId' ;;
        route-tables) query='RouteTables[].RouteTableId' ;;
        internet-gateways) query='InternetGateways[].InternetGatewayId' ;;
        vpcs) query='Vpcs[].VpcId' ;;
    esac
    local only=("$OURS")
    [ "$1" != instances ] || only+=("Name=instance-state-name,Values=pending,running,shutting-down,stopping,stopped")
    # An error of AWS ends the script here: it must never pass for "there is nothing".
    found=$(aws ec2 "describe-$1" --filters "${only[@]}" --query "$query" --output text) || return 1
    [ -z "$found" ] || [ "$found" = None ] || tr '\t' '\n' <<<"$found"
}
# All of it, asked for at the same time. One question without an answer, and there is no list.
everything() {
    local kind jobs=() job answers
    answers=$(mktemp -d)
    for kind in $KINDS budget; do
        { if [ "$kind" = budget ]; then budget; else ours "$kind"; fi; } > "$answers/$kind" &
        jobs+=($!)
    done
    for job in "${jobs[@]}"; do wait "$job" || { rm -r "$answers"; return 1; }; done
    for kind in $KINDS budget; do sed "s/^/$(printf '%-18s' "$kind") /" "$answers/$kind"; done
    rm -r "$answers"
}
KINDS="instances volumes key-pairs security-groups subnets route-tables internet-gateways vpcs"
account() { aws sts get-caller-identity --query Account --output text; }
budget() {
    local found
    found=$(aws budgets describe-budgets --account-id "$(account)" --query "Budgets[?BudgetName=='$NAME'].BudgetName" --output text) || return 1
    [ "$found" != "$NAME" ] || echo "$found"
}

show() {
    local found
    found=$(everything)
    [ -n "$found" ] || { echo "There is nothing of Forklore in this account."; return; }
    echo "$found"
    aws ec2 describe-instances --output text --filters "$OURS" \
        "Name=instance-state-name,Values=pending,running,stopping,stopped" \
        --query "Reservations[].Instances[].['The server:',State.Name,InstanceType,PublicIpAddress]"
    echo "It switches itself off at $OFF. Its disk costs a little until you delete it."
}

# What the server does by itself at its first start: it sets the day it switches itself off. AWS then
# has it as stopped, and nothing starts it again. Started by hand after that day, it stays on.
first_start() {
    cat <<T
#!/bin/bash
cat > /etc/systemd/system/forklore-off.service <<U
[Unit]
Description=Switch this server off for good
[Service]
Type=oneshot
ExecStart=/usr/bin/systemctl poweroff
U
cat > /etc/systemd/system/forklore-off.timer <<U
[Unit]
Description=The day this server switches itself off
[Timer]
OnCalendar=$OFF
AccuracySec=1min
Persistent=true
[Install]
WantedBy=timers.target
U
systemctl daemon-reload
systemctl enable --now forklore-off.timer
T
}

create() {
    [ "$(aws ec2 describe-instance-types --instance-types $TYPE --output text \
        --query "contains(InstanceTypes[0].ProcessorInfo.SupportedFeatures || \`[]\`, 'nested-virtualization')")" = True ] ||
        fail "AWS says $TYPE has no nested virtualization in $AWS_REGION. Nothing was made."
    local there
    there=$(everything)
    [ -z "$there" ] || fail "There is something of Forklore already: see it with show, or remove it with delete. Nothing was made."

    [ -n "${KEY:-}" ] || read -r -p "Your PUBLIC key, the whole line of forklore-aws.pub: " KEY
    [[ $KEY =~ ^ssh-ed25519\ [A-Za-z0-9+/=]{60,}(\ .*)?$ ]] || fail "That is not a public ed25519 key. Nothing was made."
    [ -n "${EMAIL:-}" ] || read -r -p "Email for the budget alerts: " EMAIL
    [[ $EMAIL =~ ^[^@\ ,\"\\]+@[^@\ ,\"\\]+\.[^@\ ,\"\\]+$ ]] || fail "That is not an email address. Nothing was made."

    local image zone vpc subnet gateway table group server
    # Canonical's own account.
    image=$(aws ec2 describe-images --owners 099720109477 --output text \
        --filters "Name=name,Values=ubuntu/images/hvm-ssd-gp3/ubuntu-*-26.04-amd64-server-*" "Name=state,Values=available" \
        --query 'sort_by(Images, &CreationDate)[-1].ImageId')
    [[ $image == ami-* ]] || fail "AWS has no Ubuntu 26.04 image. Nothing was made."
    zone=$(aws ec2 describe-instance-type-offerings --location-type availability-zone --filters "Name=instance-type,Values=$TYPE" \
        --output text --query 'sort_by(InstanceTypeOfferings, &Location)[0].Location')
    [[ $zone == "$AWS_REGION"* ]] || fail "$TYPE is not to be had in $AWS_REGION. Nothing was made."

    cat <<T

This makes, in account $(account), $zone:
  1 server $TYPE with Ubuntu 26.04 ($image), $DISK GB gp3, nested virtualization on
  its own network, with only ports 22, 80 and 443 open
  1 budget that mails $EMAIL at \$30 and at \$55
It costs about \$2.60 a day from now on: the server \$0.0958 an hour, the disk \$4.80 and the address \$3.60 a
month. It switches itself off at $OFF.
T
    sure "Make it?"
    trap 'echo "It stopped halfway. Run delete to remove what was made." >&2' EXIT

    # First of all, so that nothing that costs money is there without it. Credits are left out of the count:
    # with them the cost would be \$0 until they are used up, and no mail would come.
    alert() {
        echo "{\"Notification\": {\"NotificationType\": \"ACTUAL\", \"ComparisonOperator\": \"GREATER_THAN\", \"Threshold\": $1,
            \"ThresholdType\": \"ABSOLUTE_VALUE\"}, \"Subscribers\": [{\"SubscriptionType\": \"EMAIL\", \"Address\": \"$EMAIL\"}]}"
    }
    aws budgets create-budget --account-id "$(account)" --resource-tags "Key=project,Value=$NAME" \
        --budget "{\"BudgetName\": \"$NAME\", \"BudgetType\": \"COST\", \"BudgetLimit\": {\"Amount\": \"55\", \"Unit\": \"USD\"},
            \"TimeUnit\": \"CUSTOM\", \"TimePeriod\": {\"Start\": \"$(date -u +%Y-%m-%dT00:00:00Z)\", \"End\": \"2027-02-01T00:00:00Z\"},
            \"CostTypes\": {\"IncludeCredit\": false, \"IncludeRefund\": false}}" \
        --notifications-with-subscribers "[$(alert 30), $(alert 55)]"

    vpc=$(aws ec2 create-vpc --cidr-block 192.168.77.0/24 --tag-specifications "$(tags vpc)" --query Vpc.VpcId --output text)
    subnet=$(aws ec2 create-subnet --vpc-id "$vpc" --cidr-block 192.168.77.0/24 --availability-zone "$zone" \
        --tag-specifications "$(tags subnet)" --query Subnet.SubnetId --output text)
    gateway=$(aws ec2 create-internet-gateway --tag-specifications "$(tags internet-gateway)" \
        --query InternetGateway.InternetGatewayId --output text)
    aws ec2 attach-internet-gateway --internet-gateway-id "$gateway" --vpc-id "$vpc"
    table=$(aws ec2 create-route-table --vpc-id "$vpc" --tag-specifications "$(tags route-table)" \
        --query RouteTable.RouteTableId --output text)
    aws ec2 create-route --route-table-id "$table" --destination-cidr-block 0.0.0.0/0 --gateway-id "$gateway" >/dev/null
    aws ec2 associate-route-table --route-table-id "$table" --subnet-id "$subnet" >/dev/null
    group=$(aws ec2 create-security-group --group-name $NAME --description "SSH and the page" --vpc-id "$vpc" \
        --tag-specifications "$(tags security-group)" --query GroupId --output text)
    for port in 22 80 443; do
        aws ec2 authorize-security-group-ingress --group-id "$group" --protocol tcp --port $port --cidr 0.0.0.0/0 >/dev/null
    done
    aws ec2 import-key-pair --key-name $NAME --public-key-material "$(printf %s "$KEY" | base64 -w0)" \
        --cli-binary-format base64 --tag-specifications "$(tags key-pair)" >/dev/null

    server=$(aws ec2 run-instances --image-id "$image" --instance-type $TYPE --count 1 --key-name $NAME \
        --cpu-options NestedVirtualization=enabled \
        --instance-initiated-shutdown-behavior stop \
        --network-interfaces "DeviceIndex=0,SubnetId=$subnet,Groups=$group,AssociatePublicIpAddress=true,DeleteOnTermination=true" \
        --block-device-mappings "DeviceName=/dev/sda1,Ebs={VolumeSize=$DISK,VolumeType=gp3,Encrypted=true,DeleteOnTermination=true}" \
        --metadata-options HttpTokens=required,HttpPutResponseHopLimit=1 \
        --user-data "$(first_start)" \
        --tag-specifications "$(tags instance)" "$(tags volume)" "$(tags network-interface)" \
        --query 'Instances[0].InstanceId' --output text)
    aws ec2 wait instance-running --instance-ids "$server"
    trap - EXIT
    echo
    show
    echo
    echo "On your computer, in a minute:"
    echo "ssh -i ~/.ssh/forklore-aws ubuntu@$(aws ec2 describe-instances --instance-ids "$server" \
        --query 'Reservations[0].Instances[0].PublicIpAddress' --output text)"
}

delete() {
    local id vpc there servers
    there=$(everything)
    show
    [ -n "$there" ] || return 0
    sure "Delete exactly these?"
    trap 'echo "It stopped halfway. Run delete again to remove the rest." >&2' EXIT
    servers=$(ours instances)
    if [ -n "$servers" ]; then
        # shellcheck disable=SC2086  # one word for each server
        aws ec2 terminate-instances --instance-ids $servers >/dev/null
        # shellcheck disable=SC2086
        aws ec2 wait instance-terminated --instance-ids $servers
    fi
    for id in $(ours volumes); do aws ec2 delete-volume --volume-id "$id"; done
    for id in $(ours key-pairs); do aws ec2 delete-key-pair --key-name "$id" >/dev/null; done
    for id in $(ours security-groups); do aws ec2 delete-security-group --group-id "$id" >/dev/null; done
    for id in $(aws ec2 describe-route-tables --filters "$OURS" --output text \
        --query 'RouteTables[].Associations[?SubnetId].RouteTableAssociationId'); do
        aws ec2 disassociate-route-table --association-id "$id"
    done
    for id in $(ours subnets); do aws ec2 delete-subnet --subnet-id "$id"; done
    for id in $(ours route-tables); do aws ec2 delete-route-table --route-table-id "$id"; done
    for id in $(ours internet-gateways); do
        for vpc in $(ours vpcs); do aws ec2 detach-internet-gateway --internet-gateway-id "$id" --vpc-id "$vpc"; done
        aws ec2 delete-internet-gateway --internet-gateway-id "$id"
    done
    # AWS refuses this for a network that still has anything in it.
    for id in $(ours vpcs); do aws ec2 delete-vpc --vpc-id "$id"; done
    [ -z "$(budget)" ] || aws budgets delete-budget --account-id "$(account)" --budget-name $NAME
    trap - EXIT
    show
}

case ${1:-} in
    create | show | delete) "$1" ;;
    first-start) first_start ;;
    *) fail "usage: aws.sh create | show | delete" ;;
esac
